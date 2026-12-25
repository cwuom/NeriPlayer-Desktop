// 用网页的显卡接口画一个翻译好的着色器。每个效果有自己的画布，互不影响
import { ShaderProblem } from './agsl/tokens'
import { childName, SIZE_UNIFORM, uniformName, type TranslatedShader } from './agsl/translate'

const VERTEX = 'attribute vec2 a_position;\nvoid main() { gl_Position = vec4(a_position, 0.0, 1.0); }'
const CORNERS = new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1])
/** 图还没有准备好时用一个透明的点代替，不然取出来的是黑色 */
const NOTHING = new Uint8Array(4)

function compiled(gl: WebGLRenderingContext, type: number, source: string): WebGLShader {
  const shader = gl.createShader(type)
  if (!shader) throw new ShaderProblem('the graphics driver did not create a shader')
  gl.shaderSource(shader, source)
  gl.compileShader(shader)
  if (gl.getShaderParameter(shader, gl.COMPILE_STATUS)) return shader
  const reason = gl.getShaderInfoLog(shader)
  gl.deleteShader(shader)
  throw new ShaderProblem((reason ?? '').trim() || 'the graphics driver did not accept the shader')
}

function linked(gl: WebGLRenderingContext, source: string): WebGLProgram {
  const shaders = [compiled(gl, gl.VERTEX_SHADER, VERTEX), compiled(gl, gl.FRAGMENT_SHADER, source)]
  const program = gl.createProgram() as WebGLProgram
  shaders.forEach(shader => gl.attachShader(program, shader))
  gl.linkProgram(program)
  shaders.forEach(shader => gl.deleteShader(shader))
  if (gl.getProgramParameter(program, gl.LINK_STATUS)) return program
  throw new ShaderProblem((gl.getProgramInfoLog(program) ?? '').trim() || 'the shader could not be linked')
}

export class ShaderPainter {
  private readonly program: WebGLProgram
  private readonly places = new Map<string, WebGLUniformLocation | null>()

  /** 显卡不接受时抛 ShaderProblem */
  constructor(private readonly gl: WebGLRenderingContext, private readonly shader: TranslatedShader) {
    this.program = linked(gl, shader.source)
    gl.useProgram(this.program)
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer())
    gl.bufferData(gl.ARRAY_BUFFER, CORNERS, gl.STATIC_DRAW)
    const corner = gl.getAttribLocation(this.program, 'a_position')
    gl.enableVertexAttribArray(corner)
    gl.vertexAttribPointer(corner, 2, gl.FLOAT, false, 0, 0)
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, true)
    shader.children.forEach((child, unit) => this.prepareChild(child, unit))
  }

  private prepareChild(child: string, unit: number): void {
    const { gl } = this
    gl.uniform1i(this.place(childName(child)), unit)
    gl.activeTexture(gl.TEXTURE0 + unit)
    gl.bindTexture(gl.TEXTURE_2D, gl.createTexture())
    // 边长不是二的幂的图只能这样取
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE)
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE)
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR)
    this.strip(child, NOTHING)
  }

  private place(name: string): WebGLUniformLocation | null {
    if (!this.places.has(name)) this.places.set(name, this.gl.getUniformLocation(this.program, name))
    return this.places.get(name) ?? null
  }

  private select(child: string): boolean {
    const unit = this.shader.children.indexOf(child)
    if (unit >= 0) this.gl.activeTexture(this.gl.TEXTURE0 + unit)
    return unit >= 0
  }

  /** 一条一个点高的图，每个点四个字节 */
  strip(child: string, pixels: Uint8Array): void {
    const { gl } = this
    if (this.select(child)) gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, pixels.length / 4, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, pixels)
  }

  picture(child: string, source: HTMLCanvasElement): void {
    const { gl } = this
    if (this.select(child)) gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, source)
  }

  give(values: Readonly<Record<string, readonly number[]>>): void {
    for (const [name, value] of Object.entries(values)) this.set(uniformName(name), value)
  }

  private set(name: string, value: readonly number[]): void {
    const { gl } = this
    const place = this.place(name)
    if (!place) return
    if (value.length === 1) gl.uniform1f(place, value[0])
    else if (value.length === 2) gl.uniform2f(place, value[0], value[1])
    else if (value.length === 3) gl.uniform3f(place, value[0], value[1], value[2])
    else gl.uniform4f(place, value[0], value[1], value[2], value[3])
  }

  draw(width: number, height: number): void {
    const { gl } = this
    gl.viewport(0, 0, width, height)
    this.set(SIZE_UNIFORM, [width, height])
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4)
  }
}
