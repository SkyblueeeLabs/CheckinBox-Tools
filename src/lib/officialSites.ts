/** 各平台的官方网站（下载客户端 / 查看官方说明用）。
 *
 * 域名取自各 provider 已在使用的官方地址，不引入新的第三方来源；
 * 用户提供的下载页链接（WorkBuddy / MiniMax / Trae / 豆包）以用户实测为准。
 */
export const OFFICIAL_SITES: Record<string, string> = {
  workbuddy: "https://www.workbuddy.cn/",
  minimax: "https://code.minimax.cn/about",
  trae: "https://www.trae.cn/ide",
  qoder: "https://qoder.com.cn",
  codearts: "https://codearts.huaweicloud.com/",
  doubao: "https://www.doubao.com/download/desktop",
  zcode: "https://zcode.z.ai/",
  miaoshou: "https://catpaw.meituan.com",
  loomy: "https://loomy.xunfei.cn/",
  lingxi: "https://lingxi.wps.cn/",
  xiaohuanxiong: "https://www.xiaohuanxiong.com/",
  qwenwork: "https://qwenwork.cn/",
  dumate: "https://www.dumate.cn/",
};

export function officialSiteOf(providerId: string): string | undefined {
  return OFFICIAL_SITES[providerId];
}
