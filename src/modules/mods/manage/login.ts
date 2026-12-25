// 登录窗口走到哪一步。表单内容只在内存里经过，不存盘也不写日志
import type { InstalledMod, ModLoginSpec, ModQrCode, ModQrState } from '../types'
import { failureText, type ModText } from './failureText'
import { modServerAddress, modServerHost } from './server'

export type ModLoginWay = 'web' | 'form' | 'qr'

export function loginWays(login: ModLoginSpec): ModLoginWay[] {
  const offered: Record<ModLoginWay, boolean> = { web: !!login.web, form: login.form, qr: login.qr }
  return (['web', 'form', 'qr'] as const).filter(way => offered[way])
}

/** 登录页没写登录好了是什么样的，要用户自己说 */
export const confirmsByHand = (login: ModLoginSpec): boolean => !login.web?.done.length

export interface ModLoginForm { values: Record<string, string>, hosts: string[] }

/** 没填的也要交出去，脚本里读到的才是空文字。服务器地址写错时是 null */
export function loginForm(login: ModLoginSpec, typed: Record<string, string>): ModLoginForm | null {
  const values: Record<string, string> = {}
  const hosts: string[] = []
  for (const { key, type } of login.fields) {
    values[key] = typed[key] ?? ''
    if (type !== 'server') continue
    values[key] = modServerAddress(values[key])
    const host = modServerHost(values[key])
    if (!host) return null
    hosts.push(host)
  }
  return { values, hosts }
}

export interface ModLoginState {
  busy: boolean
  error: ModText | null
  code: { text: string, hint: string, state: ModQrState } | null
  /** 登录好了，窗口可以关掉 */
  done: boolean
}

export const LOGIN_IDLE: ModLoginState = { busy: false, error: null, code: null, done: false }

export interface ModLoginPort {
  login(form: ModLoginForm): Promise<unknown>
  startQr(): Promise<ModQrCode>
  checkQr(ticket: unknown): Promise<ModQrState>
  /** 用户自己关掉网页时是 null */
  openWeb(): Promise<string | null>
}

export const QR_POLL_MS = 2_000
/** 五分钟没人扫就不再问了，模组可以停下来 */
export const QR_POLLS = 150
/** 偶尔断一次网不算失败 */
const QR_FAILURES = 3

const pause = (ms: number) => new Promise<void>(resolve => { setTimeout(resolve, ms) })

export class ModLogin {
  private turn = 0

  constructor(
    private readonly port: ModLoginPort,
    private readonly show: (state: ModLoginState) => void,
    private readonly wait: (ms: number) => Promise<void> = pause,
  ) {}

  submit(login: ModLoginSpec, typed: Record<string, string>): Promise<void> {
    const form = loginForm(login, typed)
    if (form) return this.attempt(() => this.port.login(form).then(() => true))
    this.reset({ error: { key: 'mods.login_bad_server' } })
    return Promise.resolve()
  }

  openWeb(): Promise<void> {
    return this.attempt(async () => {
      const name = await this.port.openWeb()
      if (name === null) this.reset()
      return name !== null
    })
  }

  /** 取一张二维码，一直问到扫好或者过期为止 */
  showCode(): Promise<void> {
    return this.attempt(async (mine) => {
      const code = await this.port.startQr()
      if (!this.isLive(mine)) return false
      this.showQr(code, 'waiting')
      return this.follow(code, mine)
    })
  }

  /** 换一种方式或者关掉窗口，还没做完的不再算数 */
  reset(state: Partial<ModLoginState> = {}): void {
    this.turn++
    this.show({ ...LOGIN_IDLE, ...state })
  }

  private isLive(mine: number): boolean {
    return mine === this.turn
  }

  private showQr({ text, hint }: ModQrCode, state: ModQrState): void {
    this.show({ ...LOGIN_IDLE, code: { text, hint, state } })
  }

  /** 返回有没有登录成功 */
  private async follow(code: ModQrCode, mine: number): Promise<boolean> {
    let failures = 0
    for (let poll = 0; poll < QR_POLLS; poll++) {
      await this.wait(QR_POLL_MS)
      if (!this.isLive(mine)) return false
      const state = await this.port.checkQr(code.ticket).catch((error: unknown) => {
        if (++failures === QR_FAILURES) throw error
        return null
      })
      if (!this.isLive(mine)) return false
      if (state === null) continue
      failures = 0
      if (state === 'done') return true
      this.showQr(code, state)
      if (state === 'expired') return false
    }
    this.showQr(code, 'expired')
    return false
  }

  /** `action` 返回 false 表示还没登录上，界面停在它最后显示的样子 */
  private async attempt(action: (mine: number) => Promise<boolean>): Promise<void> {
    const mine = ++this.turn
    this.show({ ...LOGIN_IDLE, busy: true })
    try {
      const finished = await action(mine)
      if (finished && this.isLive(mine)) this.show({ ...LOGIN_IDLE, done: true })
    } catch (error) {
      if (this.isLive(mine)) this.show({ ...LOGIN_IDLE, error: failureText(error, 'mods.login_failed') })
    }
  }
}

/** 二维码不能用了，要换一张 */
export const canRenewCode = (state: ModLoginState): boolean => !!state.error || state.code?.state === 'expired'

/** 名字下面那句话 */
export function accountText(mod: InstalledMod): ModText {
  if (!mod.grants.includes('account')) return { key: 'mods.account_not_allowed' }
  if (mod.accountName === null) return { key: 'mods.account_provided_by', args: [mod.manifest.name] }
  return { key: mod.accountExpired ? 'mods.account_expired' : 'mods.account_signed_in', args: [mod.accountName] }
}

/** 过了期的标记不再显示 */
export function shownBadge({ badge, expiresAt }: InstalledMod['accountCard'], now: number): string | null {
  return expiresAt === null || expiresAt > now ? badge : null
}
