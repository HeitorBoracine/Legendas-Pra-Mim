// scripts/generateIcon.mjs
// Gera o ícone-fonte do app (PNG 1024x1024) sem depender de nenhuma biblioteca de
// imagem: desenha num buffer RGBA e monta o PNG na mão com o zlib do próprio Node.
//
// Depois de rodar este script, use `npx tauri icon src-tauri/icons/source.png` para
// gerar todos os tamanhos e formatos que o Tauri empacota.

import { deflateSync } from "node:zlib";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const SIZE = 1024;
const RAIO = 208; // cantos arredondados, no estilo dos ícones do Windows 11

// Paleta do app (mesmo índigo do design system do Darwin Connect).
const FUNDO_TOPO = [99, 102, 241];
const FUNDO_BASE = [139, 92, 246];
const BARRA = [255, 255, 255];

/** Barras brancas que sugerem uma legenda em tela. [x, y, largura, altura] */
const BARRAS = [
  [232, 560, 560, 84],
  [232, 700, 380, 84],
];

const pixels = Buffer.alloc(SIZE * SIZE * 4);

/** Cobertura do pixel (0..1) dentro de um retângulo de cantos arredondados. */
function coberturaArredondada(x, y, left, top, width, height, raio) {
  const right = left + width;
  const bottom = top + height;
  const cx = Math.min(Math.max(x, left + raio), right - raio);
  const cy = Math.min(Math.max(y, top + raio), bottom - raio);
  const distancia = Math.hypot(x - cx, y - cy);
  if (x < left - 1 || x > right || y < top - 1 || y > bottom) return 0;
  // Faixa de 1px de antialiasing na borda.
  return Math.min(Math.max(raio - distancia + 0.5, 0), 1);
}

function misturar(indice, cor, alpha) {
  if (alpha <= 0) return;
  for (let c = 0; c < 3; c += 1) {
    const atual = pixels[indice + c];
    pixels[indice + c] = Math.round(atual * (1 - alpha) + cor[c] * alpha);
  }
  pixels[indice + 3] = Math.round(pixels[indice + 3] * (1 - alpha) + 255 * alpha);
}

for (let y = 0; y < SIZE; y += 1) {
  const t = y / (SIZE - 1);
  const fundo = FUNDO_TOPO.map((v, i) => Math.round(v + (FUNDO_BASE[i] - v) * t));

  for (let x = 0; x < SIZE; x += 1) {
    const indice = (y * SIZE + x) * 4;
    misturar(indice, fundo, coberturaArredondada(x, y, 0, 0, SIZE, SIZE, RAIO));

    for (const [bx, by, bw, bh] of BARRAS) {
      misturar(indice, BARRA, coberturaArredondada(x, y, bx, by, bw, bh, bh / 2));
    }
  }
}

// ── Montagem do PNG ────────────────────────────────────────────────────────────
const TABELA_CRC = Array.from({ length: 256 }, (_, n) => {
  let c = n;
  for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c >>> 0;
});

function crc32(buffer) {
  let c = 0xffffffff;
  for (const byte of buffer) c = TABELA_CRC[(c ^ byte) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function chunk(tipo, dados) {
  const tamanho = Buffer.alloc(4);
  tamanho.writeUInt32BE(dados.length);
  const corpo = Buffer.concat([Buffer.from(tipo, "ascii"), dados]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(corpo));
  return Buffer.concat([tamanho, corpo, crc]);
}

const ihdr = Buffer.alloc(13);
ihdr.writeUInt32BE(SIZE, 0);
ihdr.writeUInt32BE(SIZE, 4);
ihdr[8] = 8; // 8 bits por canal
ihdr[9] = 6; // RGBA
// [10] compressão, [11] filtro, [12] entrelaçamento: todos 0

// Cada linha vai precedida do byte de filtro (0 = sem filtro).
const bruto = Buffer.alloc(SIZE * (SIZE * 4 + 1));
for (let y = 0; y < SIZE; y += 1) {
  bruto[y * (SIZE * 4 + 1)] = 0;
  pixels.copy(bruto, y * (SIZE * 4 + 1) + 1, y * SIZE * 4, (y + 1) * SIZE * 4);
}

const png = Buffer.concat([
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
  chunk("IHDR", ihdr),
  chunk("IDAT", deflateSync(bruto, { level: 9 })),
  chunk("IEND", Buffer.alloc(0)),
]);

const destino = resolve(
  dirname(fileURLToPath(import.meta.url)),
  "../src-tauri/icons/source.png",
);
mkdirSync(dirname(destino), { recursive: true });
writeFileSync(destino, png);
console.log(`Ícone gerado: ${destino} (${SIZE}x${SIZE}, ${png.length} bytes)`);
