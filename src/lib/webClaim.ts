/**
 * 「没有桌面客户端时」的网页领取入口。
 *
 * 部分平台（目前只有商汤小浣熊）的每日积分必须在官方网页/客户端完成
 * 人机验证（阿里云滑块）后手动领取，工具不代签、也不假报已领取。
 * 所以当本机没有检测到桌面客户端时，「打开」动作直接把这批用户带到
 * 官方领取页，让他们在浏览器里完成签到。
 *
 * 新增平台只在 `WEB_CLAIM_URLS` 里登记一行即可。
 */
export const WEB_CLAIM_URLS: Record<string, string> = {
  xiaohuanxiong: "https://xiaohuanxiong.com/work/home",
};

/** 取某平台的官方领取页；没有登记则返回 undefined（走启动客户端的老逻辑）。 */
export function webClaimUrlOf(providerId: string): string | undefined {
  return WEB_CLAIM_URLS[providerId];
}
