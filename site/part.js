"use strict";
// Parametric part viewer for the GitHub Pages playground.
//
// `part.html?model=<slug>` loads `models/<slug>/model.json`, written by
// `tools/build_pages_site.py`.  Each frame is a binary STL that the native
// MusubiCAD CLI regenerated (OpenCASCADE) after a `set_parameter` DesignPatch,
// so the slider walks through real CAD results; nothing is approximated here.

const errorBox = document.getElementById("error");
const fail = (message) => { errorBox.textContent = message; };

// ---- column-major 4x4 matrices ----
function mul(a, b) {
  const out = new Array(16);
  for (let c = 0; c < 4; c++)
    for (let r = 0; r < 4; r++) {
      let s = 0;
      for (let k = 0; k < 4; k++) s += a[k * 4 + r] * b[c * 4 + k];
      out[c * 4 + r] = s;
    }
  return out;
}
function perspective(fovy, aspect, near, far) {
  const f = 1 / Math.tan(fovy / 2), nf = 1 / (near - far);
  return [f / aspect, 0, 0, 0, 0, f, 0, 0, 0, 0, (far + near) * nf, -1, 0, 0, 2 * far * near * nf, 0];
}
function lookAt(eye, target, up) {
  const sub = (a, b) => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
  const norm = (v) => { const l = Math.hypot(...v) || 1; return v.map((x) => x / l); };
  const cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
  const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
  const f = norm(sub(target, eye)), s = norm(cross(f, up)), u = cross(s, f);
  return [s[0], u[0], -f[0], 0, s[1], u[1], -f[1], 0, s[2], u[2], -f[2], 0, -dot(s, eye), -dot(u, eye), dot(f, eye), 1];
}

// ---- binary STL -> flat-shaded triangle soup ----
function parseStl(buffer) {
  const view = new DataView(buffer);
  if (buffer.byteLength < 84) throw new Error("STL is too short");
  const count = view.getUint32(80, true);
  if (84 + count * 50 > buffer.byteLength) throw new Error("STL is truncated (ASCII STL is not supported)");
  const pos = new Float32Array(count * 9), nor = new Float32Array(count * 9);
  const lo = [Infinity, Infinity, Infinity], hi = [-Infinity, -Infinity, -Infinity];
  for (let t = 0; t < count; t++) {
    const base = 84 + t * 50 + 12; // skip the stored normal; recompute from vertices
    const v = [];
    for (let k = 0; k < 3; k++) {
      const p = [0, 1, 2].map((a) => view.getFloat32(base + k * 12 + a * 4, true));
      v.push(p);
      for (let a = 0; a < 3; a++) { lo[a] = Math.min(lo[a], p[a]); hi[a] = Math.max(hi[a], p[a]); }
    }
    const e1 = [0, 1, 2].map((a) => v[1][a] - v[0][a]), e2 = [0, 1, 2].map((a) => v[2][a] - v[0][a]);
    const n = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
    for (let k = 0; k < 3; k++)
      for (let a = 0; a < 3; a++) { pos[t * 9 + k * 3 + a] = v[k][a]; nor[t * 9 + k * 3 + a] = n[a]; }
  }
  return { pos, nor, count: count * 3, lo, hi };
}

// ---- WebGL ----
const canvas = document.getElementById("view");
const gl = canvas.getContext("webgl", { antialias: true, premultipliedAlpha: true, alpha: true });
function program(vs, fs) {
  const p = gl.createProgram();
  for (const [type, src] of [[gl.VERTEX_SHADER, vs], [gl.FRAGMENT_SHADER, fs]]) {
    const s = gl.createShader(type); gl.shaderSource(s, src); gl.compileShader(s); gl.attachShader(p, s);
  }
  gl.linkProgram(p);
  return p;
}
const solid = gl && program(
  "attribute vec3 p; attribute vec3 n; uniform mat4 VP; varying vec3 vn;" +
  "void main(){ vn = n; gl_Position = VP * vec4(p, 1.0); }",
  "precision mediump float; uniform vec3 color; varying vec3 vn;" +
  "void main(){ vec3 n = normalize(vn);" +
  " float s = 0.32 + 0.58 * abs(dot(n, normalize(vec3(0.35, -0.55, 0.75)))) + 0.18 * abs(dot(n, normalize(vec3(-0.6, 0.3, 0.4))));" +
  " gl_FragColor = vec4(min(color * s, vec3(1.0)), 1.0); }");
const flat = gl && program(
  "attribute vec3 p; uniform mat4 VP; void main(){ gl_Position = VP * vec4(p, 1.0); }",
  "precision mediump float; uniform vec4 color; void main(){ gl_FragColor = color; }");
function buffer(array) { const b = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER, b); gl.bufferData(gl.ARRAY_BUFFER, array, gl.STATIC_DRAW); return b; }

const state = { frames: [], index: 0, centre: [0, 0, 0], radius: 1, lo: [0, 0, 0], grid: null, gridCount: 0 };
const camera = { yaw: -Math.PI / 4, pitch: 0.5, distance: 4 };

function frameScene() {
  const lo = [Infinity, Infinity, Infinity], hi = [-Infinity, -Infinity, -Infinity];
  for (const f of state.frames) for (let a = 0; a < 3; a++) { lo[a] = Math.min(lo[a], f.mesh.lo[a]); hi[a] = Math.max(hi[a], f.mesh.hi[a]); }
  state.lo = lo;
  state.centre = [0, 1, 2].map((a) => (lo[a] + hi[a]) / 2);
  state.radius = Math.max(1e-6, Math.hypot(hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]) / 2);
  camera.distance = state.radius * 3.6;
  const grid = [], c = state.centre, r = state.radius;
  const step = Math.pow(10, Math.floor(Math.log10(r / 2)));
  const extent = Math.ceil((r * 1.6) / step) * step;
  for (let x = -extent; x <= extent + 1e-9; x += step) {
    grid.push(c[0] + x, c[1] - extent, lo[2], c[0] + x, c[1] + extent, lo[2]);
    grid.push(c[0] - extent, c[1] + x, lo[2], c[0] + extent, c[1] + x, lo[2]);
  }
  state.grid = buffer(new Float32Array(grid));
  state.gridCount = grid.length / 3;
}

function draw() {
  if (!gl || !state.frames.length) return;
  const dpr = window.devicePixelRatio || 1;
  const w = Math.round(canvas.clientWidth * dpr), h = Math.round(canvas.clientHeight * dpr);
  if (canvas.width !== w || canvas.height !== h) { canvas.width = w; canvas.height = h; }
  gl.viewport(0, 0, w, h);
  gl.clearColor(0, 0, 0, 0);
  gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
  gl.enable(gl.DEPTH_TEST);
  const c = state.centre, r = state.radius, cp = Math.cos(camera.pitch);
  const eye = [
    c[0] + camera.distance * cp * Math.cos(camera.yaw),
    c[1] + camera.distance * cp * Math.sin(camera.yaw),
    c[2] + camera.distance * Math.sin(camera.pitch),
  ];
  const vp = mul(perspective(0.6, w / Math.max(h, 1), r * 0.02, r * 40), lookAt(eye, c, [0, 0, 1]));

  gl.useProgram(flat);
  gl.uniformMatrix4fv(gl.getUniformLocation(flat, "VP"), false, vp);
  const dark = matchMedia("(prefers-color-scheme: dark)").matches;
  gl.uniform4fv(gl.getUniformLocation(flat, "color"), dark ? [0.6, 0.65, 0.75, 0.25] : [0.2, 0.25, 0.35, 0.18]);
  gl.enable(gl.BLEND); gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
  gl.bindBuffer(gl.ARRAY_BUFFER, state.grid);
  const gp = gl.getAttribLocation(flat, "p");
  gl.enableVertexAttribArray(gp); gl.vertexAttribPointer(gp, 3, gl.FLOAT, false, 0, 0);
  gl.drawArrays(gl.LINES, 0, state.gridCount);
  gl.disableVertexAttribArray(gp);
  gl.disable(gl.BLEND);

  const mesh = state.frames[state.index].mesh;
  gl.useProgram(solid);
  gl.uniformMatrix4fv(gl.getUniformLocation(solid, "VP"), false, vp);
  gl.uniform3fv(gl.getUniformLocation(solid, "color"), [0.13, 0.47, 0.84]);
  const ap = gl.getAttribLocation(solid, "p"), an = gl.getAttribLocation(solid, "n");
  gl.bindBuffer(gl.ARRAY_BUFFER, mesh.posBuf);
  gl.enableVertexAttribArray(ap); gl.vertexAttribPointer(ap, 3, gl.FLOAT, false, 0, 0);
  gl.bindBuffer(gl.ARRAY_BUFFER, mesh.norBuf);
  gl.enableVertexAttribArray(an); gl.vertexAttribPointer(an, 3, gl.FLOAT, false, 0, 0);
  gl.drawArrays(gl.TRIANGLES, 0, mesh.count);
}

// ---- UI ----
const slider = document.getElementById("slider");
const valueLabel = document.getElementById("param-value");
const sizeLabel = document.getElementById("size");
const play = document.getElementById("play");
let model = null;

function select(index) {
  state.index = index;
  const f = state.frames[index];
  slider.value = String(index);
  valueLabel.textContent = f.expr;
  const [x, y, z] = f.size_mm;
  sizeLabel.textContent = `size ${x} × ${y} × ${z} mm · ${f.triangles} triangles`;
  draw();
}

let playing = false, last = 0, direction = 1;
function tick(t) {
  if (!playing) return;
  if (t - last > 140) {
    last = t;
    let next = state.index + direction;
    if (next < 0 || next >= state.frames.length) { direction = -direction; next = state.index + direction; }
    select(Math.max(0, Math.min(state.frames.length - 1, next)));
  }
  requestAnimationFrame(tick);
}
function stop() { playing = false; play.textContent = "Animate"; }
play.addEventListener("click", () => {
  if (playing) return stop();
  playing = true; play.textContent = "Pause"; requestAnimationFrame(tick);
});
slider.addEventListener("input", () => { stop(); select(Number(slider.value)); });
document.getElementById("download").addEventListener("click", () => {
  const f = state.frames[state.index];
  const a = document.createElement("a");
  a.href = f.url; a.download = `${model.slug}-${f.file}`;
  a.click();
});

const pointers = new Map();
const clampDistance = (d) => Math.min(state.radius * 20, Math.max(state.radius * 0.8, d));
canvas.addEventListener("pointerdown", (e) => { canvas.setPointerCapture(e.pointerId); pointers.set(e.pointerId, [e.clientX, e.clientY]); });
canvas.addEventListener("pointerup", (e) => pointers.delete(e.pointerId));
canvas.addEventListener("pointercancel", (e) => pointers.delete(e.pointerId));
canvas.addEventListener("pointermove", (e) => {
  const prev = pointers.get(e.pointerId);
  if (!prev) return;
  if (pointers.size === 2) {
    const [a, b] = [...pointers.values()];
    const before = Math.hypot(a[0] - b[0], a[1] - b[1]);
    pointers.set(e.pointerId, [e.clientX, e.clientY]);
    const [c, d] = [...pointers.values()];
    const after = Math.hypot(c[0] - d[0], c[1] - d[1]);
    if (before > 0 && after > 0) camera.distance = clampDistance(camera.distance * before / after);
  } else {
    camera.yaw -= (e.clientX - prev[0]) * 0.008;
    camera.pitch = Math.min(1.5, Math.max(-0.2, camera.pitch + (e.clientY - prev[1]) * 0.008));
    pointers.set(e.pointerId, [e.clientX, e.clientY]);
  }
  draw();
});
canvas.addEventListener("wheel", (e) => {
  e.preventDefault();
  camera.distance = clampDistance(camera.distance * Math.exp(e.deltaY * 0.001));
  draw();
}, { passive: false });
addEventListener("resize", draw);

async function load() {
  if (!gl) return fail("WebGL is not available in this browser.");
  const slug = new URLSearchParams(location.search).get("model");
  if (!slug || !/^[a-z0-9_-]+$/.test(slug)) return fail("Pick a model from the index page.");
  const base = `models/${slug}/`;
  const response = await fetch(base + "model.json");
  if (!response.ok) return fail(`Unknown model '${slug}'.`);
  model = await response.json();
  document.title = `${model.title} · MusubiCAD`;
  document.getElementById("title").textContent = model.title;
  document.getElementById("subtitle").textContent = `${model.description} · ${model.document}`;
  document.getElementById("param-name").textContent = model.parameter;
  slider.max = String(model.frames.length - 1);
  state.frames = await Promise.all(model.frames.map(async (f) => {
    const url = base + f.file;
    const res = await fetch(url);
    if (!res.ok) throw new Error(`missing ${url}`);
    const mesh = parseStl(await res.arrayBuffer());
    mesh.posBuf = buffer(mesh.pos); mesh.norBuf = buffer(mesh.nor);
    return { ...f, url, mesh };
  }));
  frameScene();
  select(model.initial ?? 0);
}
load().catch((error) => fail(String(error)));
