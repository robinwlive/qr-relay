//! TLS：显示端自签证书 + 发送端按指纹 pinning。
//!
//! 不做 CA 体系。配对二维码里带证书 SHA-256 指纹，发送端只接受这一张证书，
//! 等价于 SSH 的 known_hosts 模型，但指纹由二维码当面传递。

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, Error as TlsError, SignatureScheme};
use sha2::{Digest, Sha256};
use std::error::Error;
use std::net::IpAddr;
use std::sync::Arc;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

pub fn sha256_hex(bytes: &[u8]) -> String {
    let d = Sha256::digest(bytes);
    hex::encode(d)
}

pub struct DisplayTls {
    pub cert_der: Vec<u8>,
    pub key_der: Vec<u8>,
    pub fingerprint: String,
}

impl DisplayTls {
    pub fn generate() -> Result<Self, Box<dyn Error + Send + Sync>> {
        Self::generate_with_ips(&[])
    }

    /// 生成自签证书，并把本机 IP 写进 SAN——鸿蒙 TLSSocket 会按连接地址校验主机名，
    /// 只有 DNS 名而没有 IP 时，手机用 IP 连接会握手失败。
    pub fn generate_with_ips(ips: &[IpAddr]) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let key_pair = rcgen::KeyPair::generate()?;
        let mut params = rcgen::CertificateParams::new(vec!["qrrelay.local".to_string()])?;
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "QR Relay Display");
        for ip in ips {
            params
                .subject_alt_names
                .push(rcgen::SanType::IpAddress(*ip));
        }
        let cert = params.self_signed(&key_pair)?;
        let cert_der = cert.der().to_vec();
        let key_der = key_pair.serialize_der();
        let fingerprint = sha256_hex(&cert_der);
        Ok(Self {
            cert_der,
            key_der,
            fingerprint,
        })
    }

    pub fn from_store(cert_der: Vec<u8>, key_der: Vec<u8>) -> Self {
        let fingerprint = sha256_hex(&cert_der);
        Self {
            cert_der,
            key_der,
            fingerprint,
        }
    }
}

pub fn server_config(
    tls: &DisplayTls,
) -> Result<Arc<rustls::ServerConfig>, Box<dyn Error + Send + Sync>> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cert = CertificateDer::from(tls.cert_der.clone());
    let key = PrivateKeyDer::Pkcs8(tls.key_der.clone().into());
    let cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)?;
    Ok(Arc::new(cfg))
}

#[derive(Debug)]
struct PinnedVerifier {
    fingerprint: String,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl PinnedVerifier {
    fn new(fingerprint: String) -> Self {
        Self {
            fingerprint,
            provider: Arc::new(rustls::crypto::ring::default_provider()),
        }
    }
}

impl ServerCertVerifier for PinnedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        let got = sha256_hex(end_entity.as_ref());
        if got.eq_ignore_ascii_case(&self.fingerprint) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(TlsError::General(format!(
                "certificate fingerprint mismatch: got {got}"
            )))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// 连接显示端，只信任指纹为 `fingerprint` 的那张证书。
pub async fn connect_pinned(
    host: &str,
    port: u16,
    fingerprint: &str,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>, Box<dyn Error + Send + Sync>> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinnedVerifier::new(fingerprint.to_string())))
        .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(cfg));
    let tcp = TcpStream::connect((host, port)).await?;
    let server_name = ServerName::try_from("qrrelay.local")?;
    Ok(connector.connect(server_name, tcp).await?)
}
