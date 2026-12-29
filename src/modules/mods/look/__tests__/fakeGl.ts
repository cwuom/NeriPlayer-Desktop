/** 不会真的画的显卡接口，只记下给了它什么 */
export function fakeGl({ compiles = true, links = true } = {}) {
  const uniforms: Record<string, number[]> = {}
  const uploads: number[] = []
  const stripPixels: Record<number, Uint8Array> = {}
  const draws: [number, number][] = []
  const sources: string[] = []
  const canvas = { width: 300, height: 150 }
  const set = (place: string, ...values: number[]): void => { uniforms[place] = values }
  const known: Record<string, unknown> = {
    canvas,
    createShader: () => ({}), createProgram: () => ({}), createBuffer: () => ({}), createTexture: () => ({}),
    shaderSource: (_: unknown, source: string) => { sources.push(source) },
    getShaderParameter: () => compiles, getShaderInfoLog: () => 'ERROR: 0:7: syntax\n',
    getProgramParameter: () => links, getProgramInfoLog: () => '',
    getAttribLocation: () => 0, getUniformLocation: (_: unknown, name: string) => (name === 'm_unused' ? null : name),
    uniform1i: set, uniform1f: set, uniform2f: set, uniform3f: set, uniform4f: set,
    texImage2D: (...args: unknown[]) => {
      const width = args.length > 6 ? args[3] as number : -1
      uploads.push(width)
      if (args[8] instanceof Uint8Array) stripPixels[width] = args[8].slice()
    },
    drawArrays: () => { draws.push([canvas.width, canvas.height]) },
  }
  const gl = new Proxy(known, {
    get: (target, name: string) => (name in target ? target[name] : /^[A-Z_\d]+$/.test(name) ? name.length : () => {}),
  }) as unknown as WebGLRenderingContext
  return { gl, canvas, uniforms, uploads, stripPixels, draws, sources }
}
