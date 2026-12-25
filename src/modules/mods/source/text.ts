/** 界面上只有一行的地方用。空的时候是 null */
export const oneLine = (text: string | null | undefined, limit: number): string | null =>
  (text ?? '').replace(/\s*[\r\n]\s*/g, ' ').trim().slice(0, limit) || null
