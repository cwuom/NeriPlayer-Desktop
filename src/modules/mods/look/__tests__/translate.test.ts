import { describe, expect, it } from 'vitest'
import { translateShader } from '../agsl/translate'
import { ShaderProblem } from '../agsl/tokens'
import { realShaders } from './shaders'

const inMain = (code: string, before = ''): string => `${before}\nhalf4 main(float2 p) {\n${code}\nreturn half4(1.0);\n}`
/** 去掉自己补上的部分，只看翻译出来的 */
const bodyOf = (code: string, before = ''): string => {
  const { source } = translateShader(inMain(code, before))
  return source.slice(source.indexOf('vec4 m_main'))
}

describe('real shaders', () => {
  const shaders = realShaders()

  it('finds the bundled mods and the examples', () => expect(shaders.length).toBeGreaterThanOrEqual(14))

  it.each(shaders)('%s', (_, shader) => {
    const { source, uniforms } = translateShader(shader)
    expect(source).not.toMatch(/\b(?:half|float)[234]\b/)
    expect(source).toMatch(/gl_FragColor/)
    expect(uniforms.resolution).toBe(2)
  })

  it('is stable for one of them', () => {
    const { source, children, uniforms } = translateShader(shaders.find(([name]) => name.startsWith('spectrum-bars'))![1])
    expect(children).toEqual(['spectrum'])
    expect(uniforms).toEqual({ resolution: 2, accent: 4, height: 1 })
    expect(source).toContain('uniform sampler2D neri_child_spectrum;')
    expect(source).toContain('const float m_BARS = 40.0;')
  })
})

describe('types', () => {
  it('turns whole numbers into floats where a float is wanted', () => {
    expect(bodyOf('float a = 1; a = 2 * a + 3; a *= 2;')).toContain('float m_a = 1.0;\nm_a = (2.0 * m_a) + 3.0;\nm_a *= 2.0;')
    expect(bodyOf('int n = 3; float b = n;')).toContain('int m_n = 3;\nfloat m_b = float(m_n);')
    expect(bodyOf('float c = max(p.x, 0); float d = true ? 1 : p.y;'))
      .toContain('float m_c = max(m_p.x, 0.0);\nfloat m_d = true ? 1.0 : m_p.y;')
  })

  it('passes whole numbers to own functions the way they are declared', () => {
    const before = 'float twice(float x) { return x * 2; }\nint twice(int x) { return x + x; }\nfloat one() { return 1; }'
    expect(bodyOf('float a = twice(1.0) + one(); int b = twice(2);', before))
      .toContain('float m_a = m_twice(1.0) + m_one();\nint m_b = m_twice(2);')
    expect(translateShader(inMain('', before)).source).toContain('return 1.0;')
    expect(bodyOf('float a = half2x2(1.0, 0.0, 0.0, 1.0)[0].x;')).toContain('mat2(1.0, 0.0, 0.0, 1.0)[0].x')
  })

  it('knows what matrices and vectors make', () => {
    const code = 'float2x2 m = float2x2(1, 0, 0, 1); float2 a = m * p; float2 b = p * m; float2x2 c = m * m * 2; bool e = a == b;'
    expect(bodyOf(code)).toContain('mat2 m_c = (m_m * m_m) * 2.0;')
    expect(bodyOf('int3 i = int3(1, 2, 3); float3 f = float3(1.0) * i;')).toContain('vec3(1.0) * vec3(m_i)')
  })

  it('knows what the built-in functions give back', () => {
    expect(bodyOf('float a = max(1, 2); half3 b = mix(half3(0.0), half3(1.0), 0.5); bool c = any(lessThan(p, p)); bool2 d = not(equal(p, p));'))
      .toContain('float m_a = max(1.0, 2.0);\nvec3 m_b = mix(vec3(0.0), vec3(1.0), 0.5);\nbool m_c = any(lessThan(m_p, m_p));\nbvec2 m_d = not(equal(m_p, m_p));')
  })

  it('reads loops with and without their parts', () => {
    expect(bodyOf('float a = 0; for (int i = 0; i < 3; i++) a += 1; for (;;) { break; }'))
      .toMatch(/for \(int m_i = 0; m_i < 3; m_i\+\+\) m_a \+= 1\.0;\s+for \(; ; \) \{\s*break;/)
  })

  it('writes out swizzles with constants and of single numbers', () => {
    expect(bodyOf('half3 c = half3(1.0); half4 d = c.rgb1; float2 e = p.x.xx; float2 f = c.b0; float g = p.x.x;'))
      .toContain('vec4 m_d = vec4(m_c.r, m_c.g, m_c.b, 1.0);\nvec2 m_e = vec2(m_p.x, m_p.x);\nvec2 m_f = vec2(m_c.b, 0.0);')
  })

  it('reads arrays both ways', () => {
    const code = 'float a[2]; float[2] b; a[0] = 1; b[1] = a[0]; const int N = 2; float4 c[N]; c[0].x = 1;'
    expect(bodyOf(code)).toContain('float m_a[2];\nfloat m_b[2];\nm_a[0] = 1.0;')
    expect(bodyOf(code)).toContain('vec4 m_c[m_N];\nm_c[0].x = 1.0;')
  })

  it('keeps structs apart from vectors', () => {
    const before = 'struct Ray { float2 from; half at[2]; };\nRay ray(float2 p) { Ray r; r.from = p; r.at[0] = 1; return r; }'
    const { source } = translateShader(inMain('Ray r = ray(p); float x = r.from.x + r.at[1];', before))
    expect(source).toContain('struct m_Ray {\nvec2 m_from;\nfloat m_at[2];\n};')
    expect(source).toContain('float m_x = m_r.m_from.x + m_r.m_at[1];')
  })
})

describe('names', () => {
  it('never collides with the words of GLSL', () => {
    expect(bodyOf('float distance = distance(p, p); float input = distance; float a__b = input;'))
      .toContain('float m_distance = distance(m_p, m_p);\nfloat m_input = m_distance;\nfloat m_a_x_b = m_input;')
  })

  it('forgets a name at the end of its block', () => {
    expect(() => translateShader(inMain('{ float a = 1; } a = 2;'))).toThrow('line 3: a is not declared')
    expect(() => translateShader(inMain('for (int i = 0; i < 2; i++) {} i = 2;'))).toThrow('i is not declared')
  })
})

describe('statements', () => {
  it('keeps loops, branches and jumps', () => {
    const code = `float sum = 0;
      for (float i = 0; i < 4; i += 1) { if (i > 2) break; else if (i == 1) continue; sum += i; }
      for (int i = 0, j = 1; i < 3; i++, j++) sum += float(i * j);
      for (int i = 3; i >= 0; --i) { ; }
      if (!(sum > 1.0) && true || false) sum = -sum;`
    const body = bodyOf(code)
    expect(body).toContain('for (float m_i = 0.0; m_i < 4.0; m_i += 1.0) {')
    expect(body).toContain('if (m_i > 2.0) break; else if (m_i == 1.0) continue;')
    expect(body).toContain('for (int m_i = 0, m_j = 1; m_i < 3; m_i++, m_j++) m_sum += float(m_i * m_j);')
    expect(body).toContain('for (int m_i = 3; m_i >= 0; --m_i) {')
    expect(body).toContain('m_sum = -m_sum;')
  })

  it('reads everything a parameter can say', () => {
    const before = 'precision mediump float;\nvoid add(inout float a, const in_place b) {}'
    expect(() => translateShader(inMain('', before))).toThrow('in_place is not a type')
    const { source } = translateShader(inMain('float a; add(a, 1);', 'precision mediump float;\nvoid add(inout float a, highp float b);\nvoid add(inout float a, float b) { a += b; return; }'))
    expect(source).toContain('void m_add(inout float m_a, float m_b);')
    expect(source).toContain('m_add(m_a, 1.0);')
  })
})

describe('what GLSL does not have', () => {
  it('brings its own versions, each of them once', () => {
    const { source } = translateShader(inMain('float a = saturate(p.x) + smoothstep(1, 0, p.y); half3 c = toLinearSrgb(fromLinearSrgb(half3(a)));'))
    expect(source).toContain('neri_smoothstep(1.0, 0.0, m_p.y)')
    expect(source.match(/vec3 neri_toLinearSrgb\(vec3 c\)/g)).toHaveLength(1)
    expect(source).toContain('float neri_saturate(float x)')
  })

  it('reads shader inputs, also the ones the app does not know', () => {
    const { source, children } = translateShader('uniform shader image; uniform shader other;\nhalf4 main(float2 p) { return image.eval(p * 0.5) + other.eval(p); }')
    expect(children).toEqual(['image', 'other'])
    expect(source).toContain('return neri_eval_image(m_p * 0.5) + neri_eval_other(m_p);')
    expect(source).toContain('vec4 neri_eval_other(vec2 p) { return vec4(0.0); }')
  })

  it('drops the color marks of Android and lists what can be set', () => {
    const { uniforms, source } = translateShader(inMain('', 'layout(color) uniform half4 tint; uniform float a, b; uniform float3 many[4]; uniform int whole;'))
    expect(uniforms).toEqual({ tint: 4, a: 1, b: 1 })
    expect(source).toContain('uniform vec3 m_many[4];')
  })
})

describe('mistakes', () => {
  it.each([
    ['float a = 1 % 2;', 'operator % is not available'],
    ['while (true) {}', 'while is not available, use for'],
    ['float a = noise(p);', 'there is no function noise'],
    ['float a = p.z1q;', 'vec2 has no field z1q'],
    ['float a = 1.0', 'expected ";" before "return"'],
    ['float a = 1.0 $ 2.0;', 'unexpected character "$"'],
    ['twice(p);', 'twice does not take (vec2)'],
    ['a = 1;', 'a is not declared'],
  ])('%s', (code, message) => {
    expect(() => translateShader(inMain(code, 'float twice(float x) { return x; }'))).toThrow(message)
  })

  it('needs the right main', () => {
    expect(() => translateShader('float a() { return 1.0; }')).toThrow(new ShaderProblem('the shader needs half4 main(float2 position)'))
    expect(() => translateShader('float3 main(float2 p) { return float3(1.0); }')).toThrow('main must be')
    expect(() => translateShader('uniform shader a; half4 main(float2 p) { return a.sample(p); }')).toThrow('only have eval')
    expect(() => translateShader('uniform shader a; half4 main(float2 p) { return a.eval(1.0); }')).toThrow('eval takes one float2')
    expect(() => translateShader('precision highp float')).toThrow('expected ";"')
  })
})
