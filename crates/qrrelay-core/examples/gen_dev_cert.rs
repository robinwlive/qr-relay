//! 生成鸿蒙显示模式用的开发证书（ECDSA P-256 自签）。
//! 仅用于原型：正式发布应在设备首次运行时生成并存入 HUKS。

fn main() {
    let out_dir = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "harmony/entry/src/main/resources/rawfile".into());
    std::fs::create_dir_all(&out_dir).expect("创建目录");
    let certified =
        rcgen::generate_simple_self_signed(vec!["qrrelay.local".to_string()]).expect("生成证书");
    let cert_pem = certified.cert.pem();
    let key_pem = certified.key_pair.serialize_pem();
    std::fs::write(format!("{out_dir}/dev-cert.pem"), cert_pem).expect("写证书");
    std::fs::write(format!("{out_dir}/dev-key.pem"), key_pem).expect("写私钥");
    println!("已生成 {out_dir}/dev-cert.pem 与 dev-key.pem");
}
