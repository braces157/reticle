/**
 * The night station: a train rushes past in the rain until time stops.
 * One WebGL2 shader does the motion blur, rain, and wet reflections. Without WebGL2 a still frame is drawn instead.
 */

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface Line {
  text: string;
  english: string | null;
  rect: Rect;
}

export interface Sign {
  rect: Rect;
  lines: Line[];
}

interface Options {
  /** Platform edge and train height as fractions of the canvas height; anchor is where the LED panel stops, as a fraction of the width. */
  layout: (w: number, h: number) => { edge: number; train: number; anchor: number };
  onStill?: () => void;
}

/** Plate: y of the near platform edge. Car: where the blank signs sit, as fractions of the car. */
const PLATE_EDGE = 0.8417;
const LED: Rect = { x: 0.4285, y: 0.174, w: 0.1463, h: 0.143 };
const NOTE: Rect = { x: 0.6815, y: 0.386, w: 0.0672, h: 0.216 };

const CARS = [
  { led: '最終 霧ヶ浜', en: 'Last train to Kirigahama', note: [['駆け込み乗車は', 'Please do not'], ['おやめください', 'rush to board']] },
  { led: '次は 港町', en: 'Next stop: Minatomachi', note: [['傘のお忘れ物に', 'Please don’t forget'], ['ご注意ください', 'your umbrella']] },
  { led: '雨のため遅延', en: 'Delayed because of rain', note: [['ドアに手を', 'Keep your hands'], ['ふれないで', 'off the doors']] },
];

const SPEED = 4300;
const SHUTTER = 0.055;

const VERT = `#version 300 es
in vec2 a; void main(){ gl_Position = vec4(a, 0., 1.); }`;

const FRAG = `#version 300 es
precision highp float;
uniform sampler2D uPlate, uCars;
uniform vec2 uRes; uniform float uDpr;
uniform vec4 uPlateRect;
uniform float uEdge, uTop, uTrainH, uCar, uOff, uBlur, uRun, uRain, uFlash, uLod;
out vec4 o;

float hash(float n){ return fract(sin(n * 91.345) * 47453.545); }
float hash2(vec2 p){ return fract(sin(dot(p, vec2(12.9898, 78.233))) * 43758.545); }
float noise(vec2 p){
  vec2 i = floor(p), f = fract(p); f = f * f * (3. - 2. * f);
  return mix(mix(hash2(i), hash2(i + vec2(1, 0)), f.x), mix(hash2(i + vec2(0, 1)), hash2(i + 1.), f.x), f.y);
}
vec4 cars(vec2 p, float blur, float lod){
  float v = clamp((p.y - uTop) / uTrainH, .004, .996);
  int n = blur < 1. ? 1 : 30;
  float jit = n == 1 ? .5 : hash2(gl_FragCoord.xy);
  vec4 c = vec4(0);
  for (int i = 0; i < n; i++) {
    float x = (p.x + ((float(i) + jit) / float(n) - .5) * blur + uOff) / uCar;
    c += textureLod(uCars, vec2(fract(x), (mod(floor(x), 3.) + v) / 3.), lod);
  }
  return c / float(n);
}
float rain(vec2 p, float s, float fall, float seed){
  p.x += p.y * .07;
  float gy = s * 8.;
  float col = floor(p.x / s), r = hash(col + seed);
  float y = p.y - uRain * fall * (.8 + .4 * r) + r * 977.;
  float r2 = hash2(vec2(col + seed, floor(y / gy)));
  if (r2 > .5) return 0.;
  vec2 q = vec2((fract(p.x / s) - .3 - r2 * .8) * s, (fract(y / gy) - .5) * gy);
  float len = mix(s * .05, s * 2.6, uRun);
  q.y -= clamp(q.y, -len, len);
  float w = mix(s * .055, s * .035, uRun) + .35;
  return smoothstep(w, w * .25, length(q)) * mix(1., .4, uRun);
}

void main(){
  vec2 p = vec2(gl_FragCoord.x, uRes.y * uDpr - gl_FragCoord.y) / uDpr;
  vec2 q = p + vec2(0., sin(uRain * 61.) * 1.1 * uRun);
  vec3 c = texture(uPlate, (p - uPlateRect.xy) / uPlateRect.zw).rgb;
  float roof = smoothstep(uTop - .8, uTop + .8, q.y);
  if (p.y < uEdge) {
    // Light spilling into the wet air above the roof.
    float above = max(0., uTop + uTrainH * .075 - p.y);
    if (p.y < uTop + uTrainH * .13) c += cars(vec2(p.x, uTop + uTrainH * .42), max(uBlur, 200.), uLod + 3.).rgb * .16 * exp(-above / (uTrainH * .3));
    if (roof > 0.) { vec4 t = cars(q, uBlur, uLod); c = mix(c, t.rgb + c * (1. - t.a), roof); }
  } else {
    float d = p.y - uEdge;
    float n = noise(vec2(p.x * .018, d * .09)) - .5;
    float wet = smoothstep(.25, .7, noise(vec2(p.x * .006 + 4., d * .03)));
    vec2 m = vec2(p.x + n * 16., uEdge - d * 2.1 - 6. + n * 10.);
    float lum = dot(c, vec3(.3, .6, .1));
    vec3 r = cars(m, max(uBlur, 7.), uLod + 2.).rgb;
    c = c * .8 + r * mix(.16, .62, wet) * (.6 + lum) * exp(-d / (uTrainH * .5));
    c *= mix(.35, 1., smoothstep(0., 5., d));
  }
  float drops = rain(p, 15., 900., 1.) * .3 + rain(p, 27., 1300., 7.) * .5 + rain(p, 52., 1900., 13.) * .7;
  c += drops * (vec3(.42, .55, .62) + c * .9) * .75;
  c += uFlash * vec3(.8, .92, 1.);
  c += (hash2(gl_FragCoord.xy) - .5) / 200.;
  o = vec4(c, 1.);
}`;

const UNIFORMS = ['uPlate', 'uCars', 'uRes', 'uDpr', 'uPlateRect', 'uEdge', 'uTop', 'uTrainH', 'uCar', 'uOff', 'uBlur', 'uRun', 'uRain', 'uFlash', 'uLod'];

const loadImage = (src: string): Promise<HTMLImageElement> =>
  new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error(`Could not load ${src}`));
    img.src = src;
  });

/** Amber dot-matrix lettering, drawn dot by dot like the real panels. */
function drawLed(ctx: CanvasRenderingContext2D, text: string, r: Rect): void {
  const rows = 30;
  const pitch = r.h / rows;
  const cols = Math.floor(r.w / pitch);
  const small = document.createElement('canvas');
  small.width = cols;
  small.height = rows;
  const s = small.getContext('2d', { willReadFrequently: true })!;
  s.fillStyle = '#fff';
  s.textAlign = 'center';
  s.textBaseline = 'middle';
  let px = 25;
  do s.font = `600 ${px}px "Yu Gothic UI", "Hiragino Sans", "Noto Sans JP", sans-serif`;
  while (s.measureText(text).width > cols - 4 && --px > 10);
  s.fillText(text, cols / 2, rows / 2 + 1);
  const data = s.getImageData(0, 0, cols, rows).data;
  ctx.fillStyle = '#060504';
  ctx.fillRect(r.x, r.y, r.w, r.h);
  ctx.strokeStyle = '#aeb8bd';
  ctx.lineWidth = r.h * 0.035;
  ctx.strokeRect(r.x, r.y, r.w, r.h);
  const left = r.x + (r.w - cols * pitch) / 2;
  for (let y = 0; y < rows; y++) {
    for (let x = 0; x < cols; x++) {
      const on = data[(y * cols + x) * 4 + 3] / 255;
      ctx.fillStyle = on > 0.35 ? `rgb(255 ${150 + 50 * on} 60 / ${0.45 + on * 0.55})` : 'rgb(255 160 60 / 0.06)';
      ctx.beginPath();
      ctx.arc(left + (x + 0.5) * pitch, r.y + (y + 0.5) * pitch, pitch * 0.46, 0, 7);
      ctx.fill();
    }
  }
}

function drawNote(ctx: CanvasRenderingContext2D, lines: string[], r: Rect): void {
  ctx.fillStyle = '#e9ecea';
  ctx.fillRect(r.x, r.y, r.w, r.h);
  ctx.fillStyle = '#ff4d2e';
  ctx.fillRect(r.x, r.y, r.w, r.h * 0.13);
  ctx.fillStyle = '#15181a';
  ctx.textAlign = 'center';
  ctx.textBaseline = 'middle';
  let px = r.h * 0.3;
  const widest = () => Math.max(...lines.map((l) => ctx.measureText(l).width));
  do ctx.font = `700 ${px}px "Yu Gothic UI", "Hiragino Sans", "Noto Sans JP", sans-serif`;
  while (widest() > r.w * 0.9 && (px *= 0.96) > 5);
  lines.forEach((l, i) => ctx.fillText(l, r.x + r.w / 2, r.y + r.h * (0.4 + i * 0.32)));
}

const scaled = (f: Rect, w: number, h: number, y: number): Rect => ({ x: f.x * w, y: y + f.y * h, w: f.w * w, h: f.h * h });
const carAt = (n: number) => ((n % CARS.length) + CARS.length) % CARS.length;

interface Art {
  plate: HTMLImageElement;
  /** The three cars stacked vertically, each with its own signs. */
  atlas: HTMLCanvasElement;
  aspect: number;
}
let art: Promise<Art> | undefined;

function loadArt(): Promise<Art> {
  art ??= Promise.all([loadImage('./scene/station.webp'), loadImage('./scene/train.webp')]).then(([plate, train]) => {
    const w = window.innerWidth < 760 ? 2048 : 4096;
    const h = Math.round((w * train.naturalHeight) / train.naturalWidth);
    const atlas = document.createElement('canvas');
    atlas.width = w;
    atlas.height = h * CARS.length;
    const ctx = atlas.getContext('2d')!;
    ctx.imageSmoothingQuality = 'high';
    CARS.forEach((car, i) => {
      ctx.drawImage(train, 0, i * h, w, h);
      drawLed(ctx, car.led, scaled(LED, w, h, i * h));
      drawNote(ctx, car.note.map((l) => l[0]), scaled(NOTE, w, h, i * h));
    });
    return { plate, atlas, aspect: train.naturalWidth / train.naturalHeight };
  });
  return art;
}

export class Station {
  private W = 0;
  private H = 0;
  private dpr = 1;
  private edge = 0;
  private trainH = 0;
  private car = 0;
  private anchor = 0.5;
  private off = 0;
  private v = SPEED;
  private index = 0;
  private rainTime = 40;
  private flash = 0;
  private brake: { t: number; T: number; D: number; end: number } | null = null;
  private phase: 'run' | 'brake' | 'still' = 'run';
  private visible = true;
  private raf = 0;
  private last = 0;
  private gl: WebGL2RenderingContext | null = null;
  private u: Record<string, WebGLUniformLocation | null> = {};

  static async create(canvas: HTMLCanvasElement, options: Options): Promise<Station> {
    return new Station(canvas, options, await loadArt());
  }

  private constructor(
    readonly canvas: HTMLCanvasElement,
    private readonly options: Options,
    private readonly art: Art,
  ) {
    this.gl = canvas.getContext('webgl2', { antialias: false, alpha: false, powerPreference: 'high-performance' });
    if (this.gl) this.setup(this.gl);
    canvas.addEventListener('webglcontextlost', (e) => {
      e.preventDefault();
      cancelAnimationFrame(this.raf);
      this.raf = 0;
    });
    canvas.addEventListener('webglcontextrestored', () => {
      if (this.gl) this.setup(this.gl);
      this.render();
      this.wake();
    });
    this.resize();
    new IntersectionObserver(([e]) => {
      this.visible = e.isIntersecting;
      this.wake();
    }).observe(canvas);
  }

  get canMove(): boolean {
    return this.gl !== null;
  }

  private setup(gl: WebGL2RenderingContext): void {
    const program = gl.createProgram()!;
    for (const [type, source] of [[gl.VERTEX_SHADER, VERT], [gl.FRAGMENT_SHADER, FRAG]] as const) {
      const shader = gl.createShader(type)!;
      gl.shaderSource(shader, source);
      gl.compileShader(shader);
      if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS) && !gl.isContextLost()) console.error(gl.getShaderInfoLog(shader));
      gl.attachShader(program, shader);
    }
    gl.linkProgram(program);
    gl.useProgram(program);
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
    const a = gl.getAttribLocation(program, 'a');
    gl.enableVertexAttribArray(a);
    gl.vertexAttribPointer(a, 2, gl.FLOAT, false, 0, 0);
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, true);
    [this.art.plate, this.art.atlas].forEach((source, i) => {
      gl.activeTexture(gl.TEXTURE0 + i);
      gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, source);
      gl.generateMipmap(gl.TEXTURE_2D);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    });
    this.u = Object.fromEntries(UNIFORMS.map((name) => [name, gl.getUniformLocation(program, name)]));
    gl.uniform1i(this.u.uPlate, 0);
    gl.uniform1i(this.u.uCars, 1);
  }

  resize(): void {
    this.W = this.canvas.clientWidth;
    this.H = this.canvas.clientHeight;
    this.dpr = Math.min(window.devicePixelRatio || 1, 2);
    this.canvas.width = Math.round(this.W * this.dpr);
    this.canvas.height = Math.round(this.H * this.dpr);
    const l = this.options.layout(this.W, this.H);
    this.edge = Math.round(l.edge * this.H);
    this.trainH = l.train * this.H;
    this.car = this.trainH * this.art.aspect;
    this.anchor = l.anchor;
    if (this.phase === 'still') this.off = this.stopFor(this.index);
    if (this.phase === 'brake') this.settle();
    this.render();
  }

  /** Offset that parks a car's LED panel at the anchor point. */
  private stopFor(index: number): number {
    return (index + LED.x + LED.w / 2) * this.car - this.anchor * this.W;
  }

  private settle(): void {
    this.off = this.stopFor(this.index);
    this.v = 0;
    this.brake = null;
    this.phase = 'still';
    this.options.onStill?.();
  }

  /** Bring the train to rest over `seconds`, with car `index` in view. */
  stop(index: number, seconds: number): void {
    if (this.phase !== 'run') return;
    this.index = carAt(index);
    if (seconds === 0 || !this.gl) {
      this.settle();
      this.render();
      this.wake();
      return;
    }
    // At full speed the cars are a blur, so swapping which one is passing cannot be seen.
    const D = (Math.max(this.v, SPEED * 0.4) * seconds) / 3;
    const end = this.stopFor(this.index);
    this.brake = { t: 0, T: seconds, D, end };
    this.off = end - D;
    this.phase = 'brake';
    this.wake();
  }

  shutter(): void {
    this.flash = 0.34;
  }

  resume(): void {
    if (this.phase !== 'still' || !this.gl) return;
    this.phase = 'run';
    this.wake();
  }

  private get busy(): boolean {
    return this.visible && (this.phase !== 'still' || this.flash > 0.002);
  }

  private wake(): void {
    if (this.raf || !this.gl || !this.busy) return;
    this.last = performance.now();
    this.raf = requestAnimationFrame(this.tick);
  }

  private tick = (now: number): void => {
    this.raf = 0;
    const dt = Math.min(0.05, Math.max(0, now - this.last) / 1000);
    this.last = now;
    if (this.brake) {
      const b = this.brake;
      b.t += dt;
      const left = Math.max(0, 1 - b.t / b.T);
      this.off = b.end - b.D * left ** 3;
      this.v = (3 * b.D * left ** 2) / b.T;
      if (left === 0) this.settle();
    } else if (this.phase === 'run') {
      this.v += (SPEED - this.v) * Math.min(1, dt * 1.9);
      this.off = (this.off + this.v * dt) % (this.car * CARS.length);
    }
    this.rainTime += dt * Math.min(1, this.v / SPEED);
    this.flash = this.flash > 0.002 ? this.flash * Math.exp(-dt * 9) : 0;
    this.render();
    if (this.busy) this.raf = requestAnimationFrame(this.tick);
  };

  private plateRect(): Rect {
    const { naturalWidth: pw, naturalHeight: ph } = this.art.plate;
    const s = Math.max(this.W / pw, this.edge / (ph * PLATE_EDGE), (this.H - this.edge) / (ph * (1 - PLATE_EDGE)));
    return { x: (this.W - pw * s) / 2, y: this.edge - ph * s * PLATE_EDGE, w: pw * s, h: ph * s };
  }

  render(): void {
    const { gl, u } = this;
    const p = this.plateRect();
    if (!gl) {
      this.renderFlat(p);
      return;
    }
    gl.viewport(0, 0, this.canvas.width, this.canvas.height);
    gl.uniform2f(u.uRes, this.W, this.canvas.height / this.dpr);
    gl.uniform1f(u.uDpr, this.dpr);
    gl.uniform4f(u.uPlateRect, p.x, p.y, p.w, p.h);
    gl.uniform1f(u.uEdge, this.edge);
    gl.uniform1f(u.uTop, this.edge - this.trainH);
    gl.uniform1f(u.uTrainH, this.trainH);
    gl.uniform1f(u.uCar, this.car);
    gl.uniform1f(u.uOff, this.off);
    gl.uniform1f(u.uBlur, this.v * SHUTTER);
    gl.uniform1f(u.uRun, Math.min(1, this.v / SPEED));
    gl.uniform1f(u.uRain, this.rainTime);
    gl.uniform1f(u.uFlash, this.flash);
    gl.uniform1f(u.uLod, Math.max(0, Math.log2(this.art.atlas.width / (this.car * this.dpr)) - 0.4));
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }

  private renderFlat(p: Rect): void {
    const ctx = this.canvas.getContext('2d');
    if (!ctx) return;
    const { atlas, plate } = this.art;
    const rowH = atlas.height / CARS.length;
    ctx.setTransform(this.dpr, 0, 0, this.dpr, 0, 0);
    ctx.drawImage(plate, p.x, p.y, p.w, p.h);
    for (let n = this.index - 2; n <= this.index + 2; n++) {
      ctx.drawImage(atlas, 0, carAt(n) * rowH, atlas.width, rowH, n * this.car - this.off, this.edge - this.trainH, this.car + 1, this.trainH);
    }
  }

  /** Readable signs fully on screen, in canvas CSS pixels, left to right. */
  signs(): Sign[] {
    const out: Sign[] = [];
    for (let n = this.index - 2; n <= this.index + 2; n++) {
      const car = CARS[carAt(n)];
      const at = (f: Rect): Rect => ({
        x: (n + f.x) * this.car - this.off,
        y: this.edge - this.trainH + f.y * this.trainH,
        w: f.w * this.car,
        h: f.h * this.trainH,
      });
      const led = at(LED);
      const note = at(NOTE);
      out.push(
        { rect: led, lines: [{ text: car.led, english: car.en, rect: led }] },
        {
          rect: note,
          lines: car.note.map(([text, english], i) => ({
            text,
            english,
            rect: { x: note.x, y: note.y + note.h * (0.25 + i * 0.32), w: note.w, h: note.h * 0.3 },
          })),
        },
      );
    }
    return out.filter(({ rect: r }) => r.x > 4 && r.x + r.w < this.W - 4);
  }

  /** Copy of the picture inside `r`, at device resolution. */
  snapshot(r: Rect): HTMLCanvasElement {
    this.render();
    const out = document.createElement('canvas');
    out.width = Math.max(1, Math.round(r.w * this.dpr));
    out.height = Math.max(1, Math.round(r.h * this.dpr));
    out.getContext('2d')!.drawImage(this.canvas, r.x * this.dpr, r.y * this.dpr, out.width, out.height, 0, 0, out.width, out.height);
    return out;
  }
}
