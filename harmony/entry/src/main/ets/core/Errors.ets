import { BusinessError } from '@kit.BasicServicesKit';

/** 把 ArkTS 异常转成可读文本：JSON.stringify(Error) 会得到 "{}"。 */
export function errText(e: Object | null | undefined): string {
  if (e === null || e === undefined) {
    return String(e);
  }
  const be = e as BusinessError;
  const parts: string[] = [];
  if (be.code !== undefined) {
    parts.push('code=' + be.code);
  }
  if (be.message !== undefined && be.message.length > 0) {
    parts.push(be.message);
  }
  if (parts.length > 0) {
    return parts.join(' ');
  }
  try {
    return JSON.stringify(e);
  } catch (err) {
    return String(e);
  }
}
