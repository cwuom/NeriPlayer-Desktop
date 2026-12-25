const CHECK_MS = 50

/** 等一件马上就会好的事。等不到也不算错，后面照样会查 */
export async function until(ready: () => boolean, limitMs: number): Promise<void> {
  const stop = Date.now() + limitMs
  while (!ready() && Date.now() < stop) await new Promise(resolve => setTimeout(resolve, CHECK_MS))
}
