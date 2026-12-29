// Zero-dependency deterministic PNG + ICO + SVG brand icon generator for SeeYouMail (思邮)
import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';

const root = process.cwd();
const assetIconsDir = path.join(root, 'assets', 'icons');
const tauriIconsDir = path.join(root, 'apps', 'desktop-ui', 'src-tauri', 'icons');
fs.mkdirSync(assetIconsDir, { recursive: true });
fs.mkdirSync(tauriIconsDir, { recursive: true });

// Write crisp brand SVG
const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256">
  <defs>
    <linearGradient id="bg" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="#2563EB"/>
      <stop offset="100%" stop-color="#0EA5E9"/>
    </linearGradient>
    <linearGradient id="flap" x1="0%" y1="0%" x2="0%" y2="100%">
      <stop offset="0%" stop-color="#FFFFFF" stop-opacity="0.98"/>
      <stop offset="100%" stop-color="#E0F2FE" stop-opacity="0.92"/>
    </linearGradient>
  </defs>
  <rect x="16" y="16" width="224" height="224" rx="54" fill="url(#bg)"/>
  <rect x="48" y="72" width="160" height="112" rx="18" fill="url(#flap)"/>
  <path d="M56 84 L128 138 L200 84" fill="none" stroke="#1D4ED8" stroke-width="14" stroke-linecap="round" stroke-linejoin="round"/>
  <circle cx="196" cy="72" r="20" fill="#34D399" stroke="#FFFFFF" stroke-width="6"/>
</svg>
`;
fs.writeFileSync(path.join(assetIconsDir, 'seeyoumail.svg'), svg, 'utf8');

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) {
    c ^= buf[i];
    for (let k = 0; k < 8; k++) {
      c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
    }
  }
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const typeBuf = Buffer.from(type, 'ascii');
  const crcBuf = Buffer.alloc(4);
  crcBuf.writeUInt32BE(crc32(Buffer.concat([typeBuf, data])), 0);
  return Buffer.concat([len, typeBuf, data, crcBuf]);
}

function encodePng(width, height, rgba) {
  const signature = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  const stride = width * 4;
  const raw = Buffer.alloc((stride + 1) * height);
  for (let y = 0; y < height; y++) {
    raw[y * (stride + 1)] = 0;
    rgba.copy(raw, y * (stride + 1) + 1, y * stride, (y + 1) * stride);
  }
  const compressed = zlib.deflateSync(raw, { level: 9 });
  return Buffer.concat([
    signature,
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', compressed),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
}

function distSegment(px, py, x1, y1, x2, y2) {
  const dx = x2 - x1;
  const dy = y2 - y1;
  const len2 = dx * dx + dy * dy;
  if (len2 === 0) return Math.hypot(px - x1, py - y1);
  let t = ((px - x1) * dx + (py - y1) * dy) / len2;
  t = Math.max(0, Math.min(1, t));
  return Math.hypot(px - (x1 + t * dx), py - (y1 + t * dy));
}

function roundedRectSdf(px, py, cx, cy, hw, hh, r) {
  const qx = Math.abs(px - cx) - hw + r;
  const qy = Math.abs(py - cy) - hh + r;
  return Math.hypot(Math.max(qx, 0), Math.max(qy, 0)) + Math.min(Math.max(qx, qy), 0) - r;
}

function blend(dst, idx, r, g, b, a) {
  const sa = Math.max(0, Math.min(1, a));
  const da = dst[idx + 3] / 255;
  const outA = sa + da * (1 - sa);
  if (outA <= 0) return;
  dst[idx] = Math.round((r * sa + dst[idx] * da * (1 - sa)) / outA);
  dst[idx + 1] = Math.round((g * sa + dst[idx + 1] * da * (1 - sa)) / outA);
  dst[idx + 2] = Math.round((b * sa + dst[idx + 2] * da * (1 - sa)) / outA);
  dst[idx + 3] = Math.round(outA * 255);
}

function renderIcon(size, variant = 'normal') {
  const isUnread = variant === 'unread';
  const buf = Buffer.alloc(size * size * 4);
  const scale = size / 256;
  const aa = Math.max(0.8, 1.3 / scale);

  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const px = (x + 0.5) / scale;
      const py = (y + 0.5) / scale;
      const idx = (y * size + x) * 4;

      // Rounded square background gradient (normal: #2563EB -> #0EA5E9, unread: #EF4444 -> #DC2626)
      const bgD = roundedRectSdf(px, py, 128, 128, 112, 112, 52);
      if (bgD < aa) {
        const alpha = Math.max(0, Math.min(1, 0.5 - bgD / (aa * 1.4)));
        const t = Math.max(0, Math.min(1, (px + py) / 512));
        const r = isUnread ? Math.round(239 + (220 - 239) * t) : Math.round(37 + (14 - 37) * t);
        const g = isUnread ? Math.round(68 + (38 - 68) * t) : Math.round(99 + (165 - 99) * t);
        const b = isUnread ? Math.round(68 + (38 - 68) * t) : Math.round(235 + (233 - 235) * t);
        blend(buf, idx, r, g, b, alpha);
      }

      // Crisp white envelope body
      const envD = roundedRectSdf(px, py, 128, 128, 80, 56, 16);
      if (envD < aa) {
        const alpha = Math.max(0, Math.min(1, 0.5 - envD / (aa * 1.4)));
        const t = Math.max(0, Math.min(1, (py - 72) / 112));
        const r = isUnread ? 255 : Math.round(255 - 22 * t);
        const g = isUnread ? Math.round(255 - 18 * t) : Math.round(255 - 10 * t);
        const b = isUnread ? Math.round(255 - 18 * t) : 255;
        blend(buf, idx, r, g, b, alpha);
      }

      // Envelope V-flap fold line
      const d1 = distSegment(px, py, 58, 84, 128, 138);
      const d2 = distSegment(px, py, 128, 138, 198, 84);
      const strokeHalf = 7.2;
      const flapD = Math.min(d1, d2) - strokeHalf;
      if (flapD < aa) {
        const alpha = Math.max(0, Math.min(1, 0.5 - flapD / (aa * 1.4)));
        if (isUnread) {
          blend(buf, idx, 185, 28, 28, alpha);
        } else {
          blend(buf, idx, 29, 78, 216, alpha);
        }
      }

      // Status dot at top-right (normal: emerald, unread: bright amber-gold alert)
      const dotDist = Math.hypot(px - 196, py - 72);
      const ringD = dotDist - 23;
      if (ringD < aa) {
        const alpha = Math.max(0, Math.min(1, 0.5 - ringD / (aa * 1.4)));
        blend(buf, idx, 255, 255, 255, alpha);
      }
      const coreD = dotDist - 16.5;
      if (coreD < aa) {
        const alpha = Math.max(0, Math.min(1, 0.5 - coreD / (aa * 1.4)));
        if (isUnread) {
          blend(buf, idx, 250, 204, 21, alpha);
        } else {
          blend(buf, idx, 16, 185, 129, alpha);
        }
      }
    }
  }
  return encodePng(size, size, buf);
}

function buildIco(pngEntries) {
  const count = pngEntries.length;
  const header = Buffer.alloc(6);
  header.writeUInt16LE(0, 0);
  header.writeUInt16LE(1, 2); // ICON
  header.writeUInt16LE(count, 4);

  const dirEntries = [];
  let offset = 6 + count * 16;
  for (const { size, png } of pngEntries) {
    const entry = Buffer.alloc(16);
    entry[0] = size >= 256 ? 0 : size;
    entry[1] = size >= 256 ? 0 : size;
    entry[2] = 0;
    entry[3] = 0;
    entry.writeUInt16LE(1, 4);
    entry.writeUInt16LE(32, 6);
    entry.writeUInt32LE(png.length, 8);
    entry.writeUInt32LE(offset, 12);
    dirEntries.push(entry);
    offset += png.length;
  }
  return Buffer.concat([header, ...dirEntries, ...pngEntries.map((e) => e.png)]);
}

const png16 = renderIcon(16);
const png32 = renderIcon(32);
const png32Unread = renderIcon(32, 'unread');
const png64 = renderIcon(64);
const png128 = renderIcon(128);
const png256 = renderIcon(256);

const ico = buildIco([
  { size: 16, png: png16 },
  { size: 32, png: png32 },
  { size: 64, png: png64 },
  { size: 256, png: png256 },
]);

fs.writeFileSync(path.join(assetIconsDir, 'tray-32.png'), png32);
fs.writeFileSync(path.join(assetIconsDir, 'tray-32-unread.png'), png32Unread);
fs.writeFileSync(path.join(assetIconsDir, 'icon-128.png'), png128);
fs.writeFileSync(path.join(assetIconsDir, 'icon-256.png'), png256);
fs.writeFileSync(path.join(assetIconsDir, 'seeyoumail.ico'), ico);

fs.writeFileSync(path.join(tauriIconsDir, '32x32.png'), png32);
fs.writeFileSync(path.join(tauriIconsDir, '128x128.png'), png128);
fs.writeFileSync(path.join(tauriIconsDir, '128x128@2x.png'), png256);
fs.writeFileSync(path.join(tauriIconsDir, 'icon.png'), png256);
fs.writeFileSync(path.join(tauriIconsDir, 'icon.ico'), ico);

console.log('Generated SeeYouMail brand icons successfully.');
