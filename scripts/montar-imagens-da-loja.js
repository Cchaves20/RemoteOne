// Monta as imagens da Play a partir das capturas do app.
//
//   cd client && flutter test test_loja/capturas_test.dart
//   node scripts/montar-imagens-da-loja.js
//
// Saem em `client/build/loja/`:
// - celular-N.png      1080 × 1920 (as capturas do celular, com frase em cima)
// - tablet7-N.png      1080 × 1920 (tablet de 7")
// - tablet10-N.png     1440 × 2560 (tablet de 10")
// - destaque.png       1024 × 500  (o "recurso gráfico")
//
// A tela do computador ao vivo não está aqui: ela só existe com um computador
// de verdade do outro lado (ver docs/textos-das-lojas.md, "Imagens").
const path = require('path');
const fs = require('fs');
const { chromium } = require('playwright');

const raiz = path.resolve(__dirname, '..');
const capturas = path.join(raiz, 'client/build/capturas');
const saida = path.join(raiz, 'client/build/loja');
const fontes = path.join(raiz, 'client/assets/fonts');
const icone = path.join(raiz, 'client/assets/icon/deskside.png');

// A ordem é a da loja. A frase tem uma parte destacada entre colchetes.
const telas = [
  { arquivo: 'computadores', frase: 'Seus computadores [na palma da mão]' },
  { arquivo: 'menu', frase: 'Desligue, reinicie ou suspenda [de longe]' },
  { arquivo: 'automacoes', frase: 'Um toque roda [a rotina inteira]' },
  { arquivo: 'horario', frase: 'No horário marcado, [sozinho]' },
  { arquivo: 'arquivos', frase: 'Arquivos [nos dois sentidos]' },
];

const url = (f) => 'file://' + f;

function frase(texto) {
  return texto.replace(/\[(.*?)\]/g, '<span class="destaque">$1</span>');
}

const estilo = `
@font-face { font-family: SG; font-weight: 600; src: url(${url(fontes + '/SpaceGrotesk-600.ttf')}); }
@font-face { font-family: SG; font-weight: 700; src: url(${url(fontes + '/SpaceGrotesk-700.ttf')}); }
* { margin: 0; box-sizing: border-box; }
html, body { width: 100%; height: 100%; }
body {
  background: #0B0D1A;
  background-image:
    radial-gradient(60% 40% at 20% 8%, rgba(124,77,255,.38), transparent 70%),
    radial-gradient(50% 35% at 90% 30%, rgba(34,211,238,.16), transparent 70%),
    radial-gradient(70% 40% at 50% 100%, rgba(67,100,247,.22), transparent 70%);
  color: #EEF0FF; font-family: SG, sans-serif; overflow: hidden; position: relative;
}
.frase {
  position: absolute; left: 0; right: 0; text-align: center;
  font-weight: 700; letter-spacing: -0.02em; line-height: 1.08; padding: 0 7%;
  text-wrap: balance;
}
.destaque {
  background: linear-gradient(90deg, #7C4DFF, #4364F7 55%, #22D3EE);
  -webkit-background-clip: text; background-clip: text; color: transparent;
}
.aparelho {
  position: absolute; left: 50%; transform: translateX(-50%);
  background: #05060D; border: 2px solid rgba(255,255,255,.14);
  box-shadow: 0 40px 120px rgba(0,0,0,.6), 0 0 0 1px rgba(124,77,255,.25), 0 0 80px rgba(124,77,255,.18);
}
.aparelho img { display: block; width: 100%; height: 100%; object-fit: cover; }
`;

/** Celular: a frase em cima, o aparelho saindo pela borda de baixo. */
function paginaCelular(tela, l, a) {
  const k = l / 1080;
  const larg = 760 * k;
  const borda = 22 * k;
  const altTela = (larg - 2 * borda) * (2340 / 1080);
  return `<html><head><style>${estilo}
    .frase { top: ${120 * k}px; font-size: ${92 * k}px; }
    .aparelho { top: ${430 * k}px; width: ${larg}px; height: ${altTela + 2 * borda}px;
      padding: ${borda}px; border-radius: ${96 * k}px; }
    .aparelho img { border-radius: ${76 * k}px; }
  </style></head><body>
    <div class="frase">${frase(tela.frase)}</div>
    <div class="aparelho"><img src="${url(path.join(capturas, tela.arquivo + '.png'))}"></div>
  </body></html>`;
}

/** Tablet: o aparelho inteiro aparece, abaixo da frase. */
function paginaTablet(tela, l, a) {
  const k = l / 1080;
  const larg = 880 * k;
  const borda = 26 * k;
  const altTela = (larg - 2 * borda) * (2560 / 1600);
  return `<html><head><style>${estilo}
    .frase { top: ${110 * k}px; font-size: ${80 * k}px; }
    .aparelho { top: ${380 * k}px; width: ${larg}px; height: ${altTela + 2 * borda}px;
      padding: ${borda}px; border-radius: ${56 * k}px; }
    .aparelho img { border-radius: ${30 * k}px; }
  </style></head><body>
    <div class="frase">${frase(tela.frase)}</div>
    <div class="aparelho"><img src="${url(path.join(capturas, tela.arquivo + '-tablet.png'))}"></div>
  </body></html>`;
}

/** O recurso gráfico: marca e frase à esquerda, o app à direita. */
function paginaDestaque() {
  return `<html><head><style>${estilo}
    body { background-image:
      radial-gradient(55% 80% at 10% 10%, rgba(124,77,255,.40), transparent 70%),
      radial-gradient(45% 70% at 85% 80%, rgba(34,211,238,.18), transparent 70%); }
    .marca { position: absolute; left: 64px; top: 70px; display: flex; align-items: center; gap: 18px;
      font-weight: 700; font-size: 40px; }
    .marca img { width: 64px; height: 64px; border-radius: 16px; }
    .titulo { position: absolute; left: 64px; top: 170px; width: 560px; font-weight: 700;
      font-size: 64px; line-height: 1.04; letter-spacing: -0.02em; }
    .aparelho { left: auto; right: 70px; transform: rotate(-6deg); top: 46px; width: 300px;
      height: 620px; padding: 10px; border-radius: 42px; }
    .aparelho img { border-radius: 33px; object-position: top; }
  </style></head><body>
    <div class="marca"><img src="${url(icone)}">Deskside</div>
    <div class="titulo">Seu computador <span class="destaque">na palma da mão.</span></div>
    <div class="aparelho"><img src="${url(path.join(capturas, 'computadores.png'))}"></div>
  </body></html>`;
}

async function foto(navegador, html, l, a, arquivo) {
  const pagina = await navegador.newPage({ viewport: { width: l, height: a }, deviceScaleFactor: 1 });
  const temp = path.join(saida, '.pagina.html');
  fs.writeFileSync(temp, html);
  await pagina.goto(url(temp));
  await pagina.evaluate(() => document.fonts.ready);
  await pagina.waitForLoadState('networkidle');
  await pagina.screenshot({ path: path.join(saida, arquivo) });
  await pagina.close();
  fs.unlinkSync(temp);
  console.log(arquivo);
}

(async () => {
  for (const t of telas) {
    for (const sufixo of ['', '-tablet']) {
      const f = path.join(capturas, t.arquivo + sufixo + '.png');
      if (!fs.existsSync(f)) throw new Error(`falta a captura ${f}: rode o flutter test antes`);
    }
  }
  fs.mkdirSync(saida, { recursive: true });
  const navegador = await chromium.launch();
  for (const [i, t] of telas.entries()) {
    await foto(navegador, paginaCelular(t, 1080, 1920), 1080, 1920, `celular-${i + 1}.png`);
    await foto(navegador, paginaTablet(t, 1080, 1920), 1080, 1920, `tablet7-${i + 1}.png`);
    await foto(navegador, paginaTablet(t, 1440, 2560), 1440, 2560, `tablet10-${i + 1}.png`);
  }
  await foto(navegador, paginaDestaque(), 1024, 500, 'destaque.png');
  await navegador.close();
})();
