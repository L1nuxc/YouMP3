import { interfaceMotion } from './ym-springs.js';

const MAX_RIPPLES = 6;
const RIPPLE_DURATION_MS = 1650;

const VERT_SRC = `
attribute vec2 a_pos;
varying vec2 v_uv;
void main() {
  v_uv = a_pos * 0.5 + 0.5;
  v_uv.y = 1.0 - v_uv.y;
  gl_Position = vec4(a_pos, 0.0, 1.0);
}
`;

const FRAG_SRC = `
precision mediump float;
uniform sampler2D u_tex;
uniform float u_aspect;
uniform int u_count;
uniform vec3 u_ripples[${MAX_RIPPLES}]; // xy = uv, z = age (0..1)
varying vec2 v_uv;

void main() {
  vec2 uv = v_uv;
  vec2 totalOffset = vec2(0.0);
  float specular = 0.0;

  for (int i = 0; i < ${MAX_RIPPLES}; i++) {
    if (i >= u_count) break;
    vec3 r = u_ripples[i];
    float age = r.z;
    if (age <= 0.0 || age >= 1.0) continue;

    vec2 delta = uv - r.xy;
    delta.x *= u_aspect;
    float dist = length(delta);

    float radius = age * 1.15;
    float bandWidth = 0.08 + age * 0.14;
    float env = exp(-pow((dist - radius) / bandWidth, 2.0));
    float fade = pow(1.0 - age, 1.65);

    // Primary ring + gentle secondary trailing wave like a real water drop
    float wave1 = sin((dist - radius) * 58.0);
    float wave2 = sin((dist - radius * 0.72) * 44.0) * 0.45 * exp(-pow((dist - radius * 0.72) / (bandWidth * 0.9), 2.0));
    float heightGrad = (wave1 * env + wave2) * fade;

    vec2 dir = dist > 0.0001 ? normalize(delta) : vec2(0.0);
    vec2 push = dir * heightGrad * 0.022;
    push.x /= max(u_aspect, 0.001);
    totalOffset += push;

    // Subtle light crest highlight for tactile water sheen
    float crest = max(0.0, cos((dist - radius) * 58.0)) * env * fade;
    float lightDir = clamp(dot(dir, normalize(vec2(-0.5, -0.7))) * 0.5 + 0.5, 0.0, 1.0);
    specular += crest * (0.14 + 0.18 * lightDir);
  }

  vec2 clampedUv = clamp(uv + totalOffset, 0.0, 1.0);
  // Subtle chromatic micro-refraction along the strongest crests
  vec2 ca = totalOffset * 0.18;
  float red = texture2D(u_tex, clamp(clampedUv + ca, 0.0, 1.0)).r;
  float green = texture2D(u_tex, clampedUv).g;
  float blue = texture2D(u_tex, clamp(clampedUv - ca, 0.0, 1.0)).b;

  vec3 color = vec3(red, green, blue) + vec3(0.92, 0.96, 1.0) * specular;
  gl_FragColor = vec4(color, 1.0);
}
`;

function compileShader(gl, type, src) {
  const shader = gl.createShader(type);
  if (!shader) return null;
  gl.shaderSource(shader, src);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    gl.deleteShader(shader);
    return null;
  }
  return shader;
}

function resolveProxyUrl(rawUrl) {
  if (!rawUrl || typeof rawUrl !== 'string') return '';
  if (rawUrl.startsWith('/') || rawUrl.startsWith(location.origin)) return rawUrl;
  if (/^https:\/\//i.test(rawUrl)) {
    return '/api/music/cover-proxy?url=' + encodeURIComponent(rawUrl);
  }
  return '';
}

function createWebGLRenderer(canvas, imgSrc) {
  const gl = canvas.getContext('webgl', {
    alpha: true,
    antialias: true,
    premultipliedAlpha: false,
  });
  if (!gl) return null;

  const vs = compileShader(gl, gl.VERTEX_SHADER, VERT_SRC);
  const fs = compileShader(gl, gl.FRAGMENT_SHADER, FRAG_SRC);
  if (!vs || !fs) return null;

  const program = gl.createProgram();
  gl.attachShader(program, vs);
  gl.attachShader(program, fs);
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    gl.deleteProgram(program);
    gl.deleteShader(vs);
    gl.deleteShader(fs);
    return null;
  }

  gl.useProgram(program);
  const quad = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, quad);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);

  const aPos = gl.getAttribLocation(program, 'a_pos');
  gl.enableVertexAttribArray(aPos);
  gl.vertexAttribPointer(aPos, 2, gl.FLOAT, false, 0, 0);

  const uAspect = gl.getUniformLocation(program, 'u_aspect');
  const uCount = gl.getUniformLocation(program, 'u_count');
  const uRipples = gl.getUniformLocation(program, 'u_ripples');

  const texture = gl.createTexture();
  let textureReady = false;
  let disposed = false;

  const proxyUrl = resolveProxyUrl(imgSrc);
  if (proxyUrl) {
    const img = new Image();
    img.crossOrigin = 'anonymous';
    img.onload = () => {
      if (disposed) return;
      try {
        gl.bindTexture(gl.TEXTURE_2D, texture);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, img);
        textureReady = true;
      } catch {
        textureReady = false;
      }
    };
    img.onerror = () => {
      textureReady = false;
    };
    img.src = proxyUrl;
  }

  return {
    isReady: () => textureReady && !disposed,
    render(ripples, now) {
      if (!textureReady || disposed) return false;
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const w = Math.max(1, Math.round(canvas.clientWidth * dpr));
      const h = Math.max(1, Math.round(canvas.clientHeight * dpr));
      if (canvas.width !== w || canvas.height !== h) {
        canvas.width = w;
        canvas.height = h;
      }
      gl.viewport(0, 0, w, h);
      gl.useProgram(program);
      gl.uniform1f(uAspect, w / h);
      gl.uniform1i(uCount, ripples.length);

      const packed = new Float32Array(MAX_RIPPLES * 3);
      for (let i = 0; i < ripples.length && i < MAX_RIPPLES; i++) {
        packed[i * 3] = ripples[i].x;
        packed[i * 3 + 1] = ripples[i].y;
        packed[i * 3 + 2] = (now - ripples[i].start) / RIPPLE_DURATION_MS;
      }
      gl.uniform3fv(uRipples, packed);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
      return true;
    },
    clear() {
      if (disposed) return;
      gl.clearColor(0, 0, 0, 0);
      gl.clear(gl.COLOR_BUFFER_BIT);
    },
    dispose() {
      disposed = true;
      try {
        gl.deleteTexture(texture);
        gl.deleteBuffer(quad);
        gl.deleteProgram(program);
        gl.deleteShader(vs);
        gl.deleteShader(fs);
        gl.getExtension('WEBGL_lose_context')?.loseContext();
      } catch {}
    },
  };
}

function renderCanvas2DFallback(canvas, ripples, now) {
  const ctx = canvas.getContext('2d');
  if (!ctx) return;
  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  const w = Math.max(1, Math.round(canvas.clientWidth * dpr));
  const h = Math.max(1, Math.round(canvas.clientHeight * dpr));
  if (canvas.width !== w || canvas.height !== h) {
    canvas.width = w;
    canvas.height = h;
  }
  ctx.clearRect(0, 0, w, h);
  const maxR = Math.hypot(w, h) * 0.95;

  for (const r of ripples) {
    const age = (now - r.start) / RIPPLE_DURATION_MS;
    if (age < 0 || age >= 1) continue;
    const cx = r.x * w;
    const cy = r.y * h;
    const ease = 1 - Math.pow(1 - age, 2.2);
    const fade = Math.pow(1 - age, 1.55);

    const drawRing = (scale, lineWidth, alpha) => {
      const radius = Math.max(1, maxR * ease * scale);
      ctx.beginPath();
      ctx.arc(cx, cy, radius, 0, Math.PI * 2);
      ctx.strokeStyle = `rgba(255, 255, 255, ${alpha * fade})`;
      ctx.lineWidth = lineWidth * dpr;
      ctx.stroke();

      ctx.beginPath();
      ctx.arc(cx, cy, Math.max(1, radius - 3 * dpr), 0, Math.PI * 2);
      ctx.strokeStyle = `rgba(0, 0, 0, ${alpha * 0.35 * fade})`;
      ctx.lineWidth = Math.max(1, lineWidth * 0.65 * dpr);
      ctx.stroke();
    };

    drawRing(1.0, 2.6, 0.42);
    if (age > 0.08) drawRing(0.72, 1.8, 0.28);
    if (age > 0.16) drawRing(0.46, 1.2, 0.18);

    const centerGrad = ctx.createRadialGradient(cx, cy, 0, cx, cy, maxR * ease * 0.22 + 12 * dpr);
    centerGrad.addColorStop(0, `rgba(255, 255, 255, ${0.14 * fade})`);
    centerGrad.addColorStop(1, 'rgba(255, 255, 255, 0)');
    ctx.fillStyle = centerGrad;
    ctx.beginPath();
    ctx.arc(cx, cy, maxR * ease * 0.22 + 12 * dpr, 0, Math.PI * 2);
    ctx.fill();
  }
}

export function mountCoverRipple(stage) {
  if (!stage) return () => {};
  const card = stage.querySelector('.expanded-cover-card');
  const art = stage.querySelector('.expanded-cover-art');
  if (!card || !art) return () => {};

  const imgEl = art.querySelector('img.expanded-cover');
  const canvas = document.createElement('canvas');
  canvas.className = 'cover-ripple-canvas';
  canvas.setAttribute('aria-hidden', 'true');
  art.append(canvas);

  let glRenderer = null;
  let glAttempted = false;
  let ripples = [];
  let frame = 0;
  let disposed = false;

  function ensureWebGL() {
    if (glAttempted || !imgEl?.src) return;
    glAttempted = true;
    try {
      glRenderer = createWebGLRenderer(canvas, imgEl.src);
    } catch {
      glRenderer = null;
    }
  }

  function clearCanvas() {
    if (glRenderer?.isReady()) {
      glRenderer.clear();
    } else {
      const ctx = canvas.getContext('2d');
      ctx?.clearRect(0, 0, canvas.width, canvas.height);
    }
    canvas.classList.remove('is-active');
  }

  function tick(now) {
    frame = 0;
    if (disposed || !stage.isConnected || !stage.closest('dialog[open]') || !interfaceMotion()) {
      ripples = [];
      clearCanvas();
      return;
    }
    ripples = ripples.filter((r) => now - r.start < RIPPLE_DURATION_MS);
    if (!ripples.length) {
      clearCanvas();
      return;
    }
    canvas.classList.add('is-active');
    if (glRenderer?.isReady()) {
      glRenderer.render(ripples, now);
    } else {
      renderCanvas2DFallback(canvas, ripples, now);
    }
    frame = requestAnimationFrame(tick);
  }

  function onPointerDown(event) {
    if (event.button !== 0 && event.pointerType === 'mouse') return;
    if (!interfaceMotion()) return;
    // Never intercept clicks on title, artist links, or any interactive control inside the cover card.
    if (event.target instanceof Element && event.target.closest('.expanded-metadata, a, button')) {
      return;
    }
    const bounds = art.getBoundingClientRect();
    if (bounds.width <= 0 || bounds.height <= 0) return;

    ensureWebGL();
    const x = Math.max(0, Math.min(1, (event.clientX - bounds.left) / bounds.width));
    const y = Math.max(0, Math.min(1, (event.clientY - bounds.top) / bounds.height));

    ripples.push({ x, y, start: performance.now() });
    if (ripples.length > MAX_RIPPLES) ripples.shift();

    // Gentle tactile press pulse on the cover frame
    card.animate([{ scale: '1' }, { scale: '0.986' }, { scale: '1' }], {
      duration: 320,
      easing: 'cubic-bezier(0.22, 1, 0.36, 1)',
    });

    if (!frame) frame = requestAnimationFrame(tick);
  }

  card.addEventListener('pointerdown', onPointerDown);

  return function dispose() {
    disposed = true;
    if (frame) {
      cancelAnimationFrame(frame);
      frame = 0;
    }
    card.removeEventListener('pointerdown', onPointerDown);
    glRenderer?.dispose();
    glRenderer = null;
    canvas.remove();
  };
}
