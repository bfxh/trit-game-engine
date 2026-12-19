// Deterministic tileable RGBA textures for the demo asset pipeline.
const fs = require("fs");
const path = require("path");
const zlib = require("zlib");

const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[n] = c >>> 0;
  }
  return table;
})();

function crc32(buf) {
  let c = 0xffffffff;
  for (const byte of buf) c = CRC_TABLE[(c ^ byte) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function chunk(type, data) {
  const typeBuf = Buffer.from(type, "ascii");
  const body = Buffer.concat([typeBuf, data]);
  const out = Buffer.alloc(8 + data.length + 4);
  out.writeUInt32BE(data.length, 0);
  body.copy(out, 4);
  out.writeUInt32BE(crc32(body), 8 + data.length);
  return out;
}

function writePng(file, width, height, pixels) {
  const stride = width * 4;
  const raw = Buffer.alloc((stride + 1) * height);
  for (let y = 0; y < height; y++) {
    raw[y * (stride + 1)] = 0;
    pixels.copy(raw, y * (stride + 1) + 1, y * stride, (y + 1) * stride);
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  const png = Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    chunk("IHDR", ihdr),
    chunk("IDAT", zlib.deflateSync(raw, { level: 9 })),
    chunk("IEND", Buffer.alloc(0)),
  ]);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, png);
  console.log(file, `${width}x${height}`, png.length, "bytes");
}

function hash(x, y, seed) {
  let h = (x * 374761393 + y * 668265263 + seed * 69069) >>> 0;
  h = (h ^ (h >>> 13)) * 1274126177;
  h ^= h >>> 16;
  return h >>> 0;
}

function clamp(v) {
  return Math.max(0, Math.min(255, Math.round(v)));
}

function floorTexture() {
  const w = 128;
  const h = 128;
  const pixels = Buffer.alloc(w * h * 4);
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const tile = ((x >> 5) + (y >> 5)) & 1;
      let r = 28 + tile * 6;
      let g = 38 + tile * 7;
      let b = 54 + tile * 9;
      if (x % 32 < 2 || y % 32 < 2) {
        r = 48;
        g = 92;
        b = 116;
      }
      const n = (hash(x, y, 7) & 15) - 7;
      const i = (y * w + x) * 4;
      pixels[i] = clamp(r + n);
      pixels[i + 1] = clamp(g + n);
      pixels[i + 2] = clamp(b + n);
      pixels[i + 3] = 255;
    }
  }
  return [w, h, pixels];
}

function stoneTexture() {
  const w = 96;
  const h = 96;
  const pixels = Buffer.alloc(w * h * 4);
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const coarse = (hash(x >> 2, y >> 2, 31) & 63) - 31;
      const fine = (hash(x, y, 11) & 31) - 15;
      const crack = ((x * 7 + y * 13 + (hash(x >> 3, y >> 3, 3) & 7)) % 47) < 2;
      const v = 78 + coarse + fine - (crack ? 42 : 0);
      const i = (y * w + x) * 4;
      pixels[i] = clamp(v * 1.05);
      pixels[i + 1] = clamp(v);
      pixels[i + 2] = clamp(v * 0.92);
      pixels[i + 3] = 255;
    }
  }
  return [w, h, pixels];
}

function crystalTexture() {
  const w = 64;
  const h = 64;
  const pixels = Buffer.alloc(w * h * 4);
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const a = Math.abs(((x + y * 2) % 32) - 16);
      const b = Math.abs(((x * 2 - y + 64) % 32) - 16);
      const facet = Math.max(0, 16 - Math.min(a, b)) * 7;
      const spark = (hash(x, y, 77) & 63) > 58 ? 70 : 0;
      const v = clamp(115 + facet + spark);
      const i = (y * w + x) * 4;
      pixels[i] = v;
      pixels[i + 1] = clamp(v * 1.03);
      pixels[i + 2] = clamp(v * 1.1);
      pixels[i + 3] = 255;
    }
  }
  return [w, h, pixels];
}

function whiteTexture() {
  const w = 8;
  const h = 8;
  const pixels = Buffer.alloc(w * h * 4, 255);
  return [w, h, pixels];
}

const root = path.join(__dirname, "..", "assets", "textures");
writePng(path.join(root, "floor.png"), ...floorTexture());
writePng(path.join(root, "stone.png"), ...stoneTexture());
writePng(path.join(root, "crystal.png"), ...crystalTexture());
writePng(path.join(root, "white.png"), ...whiteTexture());