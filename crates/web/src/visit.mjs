// Visits the page with a real browser, for the test `real_browsers_show_the_picture`. Speaks WebDriver, so that it is the
// same for every browser: node visit.mjs DRIVER BROWSER URL PIN SCREENSHOT
import { spawn } from 'node:child_process';
import { writeFile } from 'node:fs/promises';
import { setTimeout as sleep } from 'node:timers/promises';

const [driver, browserName, url, pin, screenshot] = process.argv.slice(2);
const port = 9500 + (process.pid % 400);
const process_ = spawn(driver, [`--port=${port}`], { stdio: 'ignore' });
let session = '';

async function call(method, path, body) {
  const answer = await fetch(`http://127.0.0.1:${port}${session}${path}`, { method, headers: { 'Content-Type': 'application/json' }, body: body && JSON.stringify(body) });
  const { value } = await answer.json();
  if (!answer.ok) throw new Error(`${path}: ${value.error} ${value.message}`);
  return value;
}
/** From an empty page, since a browser stays where it is if only the end of the address changes. */
const open = async (url) => { await call('POST', '/url', { url: 'about:blank' }); await call('POST', '/url', { url }); };
const run = (script, ...args) => call('POST', '/execute/sync', { script, args });
const runLong = (script, ...args) => call('POST', '/execute/async', { script, args });
const sees = (id) => run('const one = document.getElementById(arguments[0]); return !!one && one.getClientRects().length > 0', id);
const actions = (type, list, parameters) => call('POST', '/actions', { actions: [{ type, id: type, parameters, actions: list }] });

async function until(what, isSo, limit = 20000) {
  const end = Date.now() + limit;
  while (!(await isSo())) {
    if (Date.now() > end) throw new Error(`waited in vain for ${what}; the page says "${await run('return document.body.innerText')}", the picture is ${await light().catch(() => "missing")}`);
    await sleep(50);
  }
}

/** From 0, black, to 255. */
const LIGHT = `const light = () => {
  const video = document.getElementById('picture'), canvas = document.createElement('canvas');
  canvas.width = canvas.height = 90;
  const context = canvas.getContext('2d');
  context.drawImage(video, 0, 0, 90, 90);
  return context.getImageData(0, 0, 90, 90).data.reduce((sum, value, n) => sum + (n % 4 < 3 ? value : 0), 0) / 24300;
};`;
const light = () => run(`${LIGHT} return light()`);

async function visit() {
  for (let tries = 0; ; tries++) {
    try { await call('GET', '/status'); break; } catch (error) { if (tries > 100) throw error; await sleep(100); }
  }
  const options = {
    chrome: { 'goog:chromeOptions': { args: ['--headless=new', '--window-size=1000,640'] } },
    // Ubuntu lets Chrome have its sandbox, but not Edge.
    MicrosoftEdge: { 'ms:edgeOptions': { args: ['--headless=new', '--no-sandbox', '--window-size=1000,640'] } },
    firefox: { 'moz:firefoxOptions': {
      args: ['-headless', '-width', '1000', '-height', '640'],
      // Its driver keeps it from fetching H.264, which it otherwise does by itself.
      prefs: { 'media.gmp-manager.updateEnabled': true },
    } },
  }[browserName];
  const { sessionId } = await call('POST', '/session', { capabilities: { alwaysMatch: { browserName, acceptInsecureCerts: true, ...options } } });
  session = `/session/${sessionId}`;
  await call('POST', '/timeouts', { script: 30000 });

  await open(url);
  await until('H.264', () => run('return RTCRtpReceiver.getCapabilities("video").codecs.some((codec) => codec.mimeType === "video/H264")'), 180000);

  // Whoever has not paired sees the question for the code, and nothing else.
  await open(url);
  await until('the code', () => sees('code'));
  if (await sees('play')) throw new Error('a stranger sees the PC');

  await open(`${url}#${pin}`);
  await until('the scanned code', () => run('return document.getElementById("pin").value.length === 6 && !location.hash'));
  const button = await call('POST', '/element', { using: 'css selector', value: '#code .main' });
  await call('POST', `/element/${Object.values(button)[0]}/click`, {});
  await until('the picture', () => run('return document.getElementById("picture").videoWidth === 640'));
  await until('a dark picture', async () => (await light()) < 110);
  await until('the sound', () => run('const s = document.getElementById("sound"); return !s.paused && s.currentTime > 0'));
  await writeFile(screenshot, Buffer.from(await call('GET', '/screenshot'), 'base64'));

  // From the click until the picture shows what it did, which takes the input, the encoder's wait for its next picture,
  // the way back, the decoder and the screen.
  const middle = { type: 'pointerMove', duration: 0, x: 500, y: 250 };
  const delays = [];
  for (let n = 0; n < 30; n++) {
    await run(`${LIGHT}
      const video = document.getElementById('picture');
      window.delay = new Promise((done) => video.addEventListener('pointerdown', () => {
        const start = performance.now();
        const look = () => light() > 140 ? done(performance.now() - start) : video.requestVideoFrameCallback(look);
        video.requestVideoFrameCallback(look);
      }, { once: true }));`);
    await actions('pointer', [middle, { type: 'pointerDown', button: 0 }], { pointerType: 'mouse' });
    delays.push(await runLong('window.delay.then(arguments[0])'));
    await actions('pointer', [{ type: 'pointerUp', button: 0 }], { pointerType: 'mouse' });
    await until('the dark again', async () => (await light()) < 110);
  }
  delays.sort((a, b) => a - b);
  console.log(`${browserName}: from click to picture ${delays[15].toFixed(1)} ms, the slowest ${delays[29].toFixed(1)} ms`);

  await actions('key', [{ type: 'keyDown', value: 'a' }, { type: 'keyUp', value: 'a' }]);
  await sleep(200);

  // It is still paired after the page is opened anew, until it leaves.
  await open(url);
  await until('the picture without a code', () => run('return document.getElementById("picture").videoWidth === 640'));
  await runLong('fetch("/leave", { method: "POST", headers: { "X-Tether": "1" } }).then(arguments[0])');
  await open(url);
  await until('the code after it left', () => sees('code'));
}

try {
  await visit();
} catch (error) {
  console.error(error);
  process.exitCode = 1;
} finally {
  if (session) await call('DELETE', '').catch(() => {});
  process_.kill();
}
