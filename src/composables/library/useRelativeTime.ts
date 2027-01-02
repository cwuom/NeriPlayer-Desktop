import { useI18n } from 'vue-i18n'

/** 「3 小时前」这样的写法，超过一周写日期 */
export function useRelativeTime() {
  const { t, locale } = useI18n()
  return (timestamp: number): string => {
    const minutes = Math.floor((Date.now() - timestamp) / 60_000)
    if (minutes < 1) return t('recent.just_now')
    if (minutes < 60) return t('recent.minutes_ago', { count: minutes })
    const hours = Math.floor(minutes / 60)
    if (hours < 24) return t('recent.hours_ago', { count: hours })
    const days = Math.floor(hours / 24)
    if (days < 7) return t('recent.days_ago', { count: days })
    return new Date(timestamp).toLocaleDateString(locale.value)
  }
}
