// 模组没做成一件事时的说明。`code` 和脚本里读到的 `error.code` 是同一套，`message` 可能是脚本写的，只能当普通文字
export const DECLINED = 'declined'
export const EXPIRED = 'account-expired'

export class ModFailure extends Error {
  constructor(
    message: string,
    readonly code: string | null = null,
    /** 出错的是哪个文件的第几行 */
    readonly at: { file: string, line: number } | null = null,
  ) {
    super(message)
    this.name = 'ModFailure'
  }
}

/** 用户没有同意，或者自己关掉了窗口。不用再告诉他一遍 */
export const declined = () => new ModFailure('the user said no', DECLINED)

export function isDeclined(error: unknown): boolean {
  return error instanceof ModFailure && error.code === DECLINED
}

/** 后端的失败是普通对象，换成能抛的 */
export function toModFailure(error: unknown): ModFailure {
  if (error instanceof ModFailure) return error
  if (error instanceof Error) return new ModFailure(error.message)
  const value = error as { message?: unknown, code?: unknown, at?: ModFailure['at'] } | null
  if (typeof value?.message !== 'string') return new ModFailure(String(error ?? 'unknown error'))
  return new ModFailure(value.message, typeof value.code === 'string' ? value.code : null, value.at ?? null)
}
