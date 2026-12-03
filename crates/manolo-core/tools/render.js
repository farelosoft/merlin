// Renderiza los SVG de los cuadros a PNG transparentes con Chromium (Playwright).
// Uso: node render.js <ancho> <alto> <carpeta> <nombre>...
const fs = require('fs');
const path = require('path');
const { chromium } = require('playwright');
(async () => {
  const [w, h, dir, ...names] = process.argv.slice(2);
  const browser = await chromium.launch();
  const page = await browser.newPage({ viewport: { width: +w, height: +h } });
  for (const n of names) {
    const svg = fs.readFileSync(path.join(dir, n + '.svg'), 'utf8')
      .replace(/<svg([^>]*?)\s(width|height)="[^"]*"/g, '<svg$1').replace(/<svg([^>]*?)\s(width|height)="[^"]*"/g, '<svg$1')
      .replace('<svg ', `<svg width="${w}" height="${h}" `);
    await page.setContent(`<html><body style="margin:0;background:transparent">${svg}</body></html>`);
    await page.screenshot({ path: path.join(dir, n + '.png'), omitBackground: true, animations: 'disabled' });
  }
  await browser.close();
})();
