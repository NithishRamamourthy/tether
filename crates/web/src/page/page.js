// Shows this PC and sends it what the person does. The messages are those of every Tether viewer, see
// crates/proto/src/wire.rs: input packets, reports and statuses on the channel `now`, which may lose
// them, and everything else on `sure`.
'use strict';

const $ = (id) => document.getElementById(id);
const INPUT = 3, REPORT = 4, STATUS = 5;
const SHAPE = 3, FAILED = 4, NOTICE = 9, DISPLAYS = 10, SHOW = 11, ABILITIES = 13;
const PROBLEM = 'The connection to the PC was lost.';
const NO_CODEC = 'This browser cannot show H.264 video. Firefox learns it about a minute after its first start, so try again then, or use another browser.';
const NO_ANSWER = 'The PC did not answer. Is Tether open there, with "View in a browser" on?';

// Scan codes by the names that browsers give to keys. 0x100 marks the extended ones.
const KEYS = { Escape: 0x01, Minus: 0x0c, Equal: 0x0d, Backspace: 0x0e, Tab: 0x0f, BracketLeft: 0x1a, BracketRight: 0x1b,
  Enter: 0x1c, ControlLeft: 0x1d, Semicolon: 0x27, Quote: 0x28, Backquote: 0x29, ShiftLeft: 0x2a, Backslash: 0x2b,
  Comma: 0x33, Period: 0x34, Slash: 0x35, ShiftRight: 0x36, NumpadMultiply: 0x37, AltLeft: 0x38, Space: 0x39,
  CapsLock: 0x3a, NumLock: 0x45, ScrollLock: 0x46, Numpad7: 0x47, Numpad8: 0x48, Numpad9: 0x49, NumpadSubtract: 0x4a,
  Numpad4: 0x4b, Numpad5: 0x4c, Numpad6: 0x4d, NumpadAdd: 0x4e, Numpad1: 0x4f, Numpad2: 0x50, Numpad3: 0x51,
  Numpad0: 0x52, NumpadDecimal: 0x53, IntlBackslash: 0x56, F11: 0x57, F12: 0x58, KanaMode: 0x70, IntlRo: 0x73,
  Convert: 0x79, NonConvert: 0x7b, IntlYen: 0x7d, NumpadEnter: 0x11c, ControlRight: 0x11d, NumpadDivide: 0x135,
  PrintScreen: 0x137, AltRight: 0x138, Pause: 0x145, Home: 0x147, ArrowUp: 0x148, PageUp: 0x149, ArrowLeft: 0x14b,
  ArrowRight: 0x14d, End: 0x14f, ArrowDown: 0x150, PageDown: 0x151, Insert: 0x152, Delete: 0x153, MetaLeft: 0x15b,
  MetaRight: 0x15c, ContextMenu: 0x15d };
[...'QWERTYUIOP'].forEach((key, n) => { KEYS['Key' + key] = 0x10 + n; });
[...'ASDFGHJKL'].forEach((key, n) => { KEYS['Key' + key] = 0x1e + n; });
[...'ZXCVBNM'].forEach((key, n) => { KEYS['Key' + key] = 0x2c + n; });
[...'1234567890'].forEach((key, n) => { KEYS['Digit' + key] = 0x02 + n; });
for (let n = 1; n <= 10; n++) KEYS['F' + n] = 0x3a + n;

/** Every event once and in order over a channel that loses messages, as in crates/stream/src/order.rs: each
 * message repeats what is not confirmed, and clicks and keys go twice. */
class Outbox {
  constructor(send) {
    this.send = send;
    this.first = 0;
    this.events = [];
    this.sent = 0;
    this.sentAt = -1e9;
    this.urgent = false;
    this.copy = false;
  }

  push(bytes, movement) {
    const last = this.events.at(-1);
    if (movement) {
      // Only what was never sent may still change.
      if (this.events.length > this.sent && last.movement && last.bytes[0] === bytes[0] && movement(last.bytes, bytes)) return;
      if (this.events.length >= 1000) return;
    }
    this.urgent ||= !movement;
    this.events.push({ bytes, movement: !!movement });
  }

  flush(roundTrip) {
    if (!this.events.length) return;
    const now = performance.now(), since = now - this.sentAt;
    const isNew = this.sent < Math.min(this.events.length, 200);
    const wait = isNew ? (this.urgent ? 0 : 1) : this.copy ? 1 : Math.max(10, roundTrip * 1.5);
    if (since < wait) return;
    const some = this.events.slice(0, 200);
    const message = new Uint8Array(5 + some.length * 5);
    message[0] = INPUT;
    new DataView(message.buffer).setUint32(1, this.first);
    some.forEach((event, n) => message.set(event.bytes, 5 + n * 5));
    this.send(message);
    this.sent = Math.max(this.sent, some.length);
    this.sentAt = now;
    this.copy = this.urgent;
    this.urgent = false;
    if (this.copy) setTimeout(() => this.flush(roundTrip), 2);
  }

  confirmed(next) {
    const count = next - this.first;
    if (count <= 0 || count > this.sent) return;
    this.events.splice(0, count);
    this.sent -= count;
    this.first = next;
  }
}

/** Newer positions take the place of older ones. */
const replace = (old, bytes) => { old.set(bytes); return true; };
const add = (old, bytes) => {
  const [a, b] = [old, bytes].map((all) => new DataView(all.buffer));
  const [x, y] = [1, 3].map((at) => a.getInt16(at) + b.getInt16(at));
  if (Math.max(Math.abs(x), Math.abs(y)) > 32767) return false;
  a.setInt16(1, x);
  a.setInt16(3, y);
  return true;
};
const pair = (tag, x, y) => {
  const bytes = new Uint8Array(5), view = new DataView(bytes.buffer);
  bytes[0] = tag;
  view.setInt16(1, x);
  view.setInt16(3, y);
  return bytes;
};
const clamp = (value, low, high) => Math.min(high, Math.max(low, Math.round(value)));

let show = null;
let refresh = 60;

/** One connection to the PC. */
class Show {
  constructor(codec) {
    this.codec = codec;
    this.roundTrip = 5;
    this.trips = [];
    this.totals = { received: 0, expected: 0, bytes: 0 };
    this.shapes = new Map();
    this.pointer = { visible: true, shape: 0 };
    this.outbox = new Outbox((bytes) => this.now.readyState === 'open' && this.now.send(bytes));
    this.touch = false;
    this.fingers = new Map();
    this.displays = { shown: 0, count: 1 };
    this.pictures = 0;
    this.ticked = 0;
    this.timers = [];
  }

  async start() {
    const pc = this.pc = new RTCPeerConnection();
    const video = pc.addTransceiver('video', { direction: 'recvonly' });
    pc.addTransceiver('audio', { direction: 'recvonly' });
    const mime = this.codec === 'h265' ? 'video/h265' : 'video/h264';
    const all = RTCRtpReceiver.getCapabilities('video').codecs;
    const usable = all.filter((codec) => [mime, 'video/rtx'].includes(codec.mimeType.toLowerCase()));
    if (!usable.length || usable.every((codec) => codec.mimeType.toLowerCase() === 'video/rtx')) throw new Error(NO_CODEC);
    if (video.setCodecPreferences) video.setCodecPreferences(usable);
    this.now = pc.createDataChannel('now', { ordered: false, maxRetransmits: 0 });
    this.sure = pc.createDataChannel('sure');
    for (const channel of [this.now, this.sure]) channel.binaryType = 'arraybuffer';
    this.now.onmessage = (event) => this.status(new DataView(event.data));
    this.sure.onmessage = (event) => this.message(new Uint8Array(event.data));
    pc.ontrack = ({ track, receiver }) => {
      // Apart from each other, so that neither waits for the other.
      (track.kind === 'video' ? $('picture') : $('sound')).srcObject = new MediaStream([track]);
      if ('jitterBufferTarget' in receiver) receiver.jitterBufferTarget = 0;
      if (track.kind === 'audio') $('sound').play().catch(() => { $('hear').hidden = false; });
    };
    pc.onconnectionstatechange = () => {
      if (pc.connectionState === 'failed') this.end(PROBLEM, true);
    };
    const offer = await pc.createOffer();
    // Without this, browsers mix the sound down to one side.
    offer.sdp = offer.sdp.replace(/(a=fmtp:\d+ .*useinbandfec=1)/g, '$1;stereo=1');
    await pc.setLocalDescription(offer);
    const answer = await ask('/show', `${this.codec} ${refresh}\n${offer.sdp}`);
    if (answer.status === 401) return 'unpaired';
    const text = await answer.text();
    if (!answer.ok) throw new Error(text || NO_ANSWER);
    await pc.setRemoteDescription({ type: 'answer', sdp: text });
    this.timers = [setInterval(() => this.tick(), 4), setInterval(() => this.report(), 50), setInterval(() => this.measure(), 200)];
    this.begun = performance.now();
    return 'shown';
  }

  /** `again` if trying once more may help. */
  end(why, again) {
    if (show !== this) return;
    show = null;
    this.close();
    ended(why, again && this.pictures > 0);
  }

  close() {
    this.timers.forEach(clearInterval);
    this.pc.close();
    if (document.pointerLockElement) document.exitPointerLock();
  }

  tick() {
    this.ticked = performance.now();
    this.outbox.flush(this.roundTrip);
  }

  report() {
    // The PC rests while nobody looks.
    if (document.hidden || this.now.readyState !== 'open') return;
    const view = new DataView(new ArrayBuffer(42));
    view.setUint8(0, REPORT);
    view.setBigUint64(1, BigInt(Math.round(performance.now() * 1e6)));
    view.setBigUint64(14, BigInt(this.totals.received));
    view.setBigUint64(22, BigInt(this.totals.expected));
    view.setBigUint64(30, BigInt(this.totals.bytes));
    view.setUint32(38, Math.max(0, Math.min(...this.trips.slice(-3)) - Math.min(...this.trips)) * 1000 || 0);
    this.now.send(view.buffer);
  }

  async measure() {
    for (const one of (await this.pc.getStats()).values()) {
      if (one.type !== 'inbound-rtp' || one.kind !== 'video') continue;
      this.pictures = one.framesDecoded;
      this.totals.received = Math.max(this.totals.received, one.packetsReceived);
      this.totals.expected = Math.max(this.totals.expected, one.packetsReceived + Math.max(0, one.packetsLost));
      this.totals.bytes = Math.max(this.totals.bytes, one.bytesReceived);
      // This browser says that it knows HEVC and then shows nothing.
      if (this.codec === 'h265' && !this.pictures && one.packetsReceived > 20 && performance.now() - this.begun > 4000) {
        this.close();
        show = null;
        connect('h264');
        return;
      }
    }
  }

  status(view) {
    if (view.byteLength !== 43 || view.getUint8(0) !== STATUS) return;
    this.outbox.confirmed(view.getUint32(29));
    // While this page was busy, the answer waited here and not on the way.
    const now = performance.now(), echo = Number(view.getBigUint64(1)) / 1e6;
    if (echo > 0 && echo !== this.echo && now - this.ticked < 8) {
      this.roundTrip = now - echo;
      this.trips.push(this.roundTrip);
      if (this.trips.length > 200) this.trips.shift();
    }
    this.echo = echo;
    const pointer = { visible: !!view.getUint8(33), shape: view.getUint32(35) };
    if (pointer.visible !== this.pointer.visible || pointer.shape !== this.pointer.shape) {
      this.pointer = pointer;
      this.drawPointer();
    }
  }

  drawPointer() {
    const shape = this.shapes.get(this.pointer.shape);
    $('picture').style.cursor = !this.pointer.visible ? 'none' : shape || 'default';
    // A program on the PC takes the mouse for itself, or gives it back.
    if (this.pointer.visible && document.pointerLockElement) document.exitPointerLock();
  }

  message(bytes) {
    const view = new DataView(bytes.buffer);
    const words = () => new TextDecoder().decode(bytes.subarray(1));
    switch (bytes[0]) {
      case SHAPE: return this.shape(view, bytes);
      case FAILED: return this.end(words(), false);
      case NOTICE: return toast(words());
      case DISPLAYS:
        this.displays = { shown: bytes[1], count: (bytes.length - 2) / 4 };
        $('screen').hidden = this.displays.count < 2;
        return undefined;
      case ABILITIES:
        this.touch = !!(bytes[1] & 1);
        return undefined;
      default: return undefined;
    }
  }

  shape(view, bytes) {
    const [width, height, x, y] = [5, 7, 9, 11].map((at) => view.getUint16(at));
    const canvas = document.createElement('canvas');
    // Browsers take a pointer in their own pixels, and none that is larger than this.
    const scale = Math.min(1 / devicePixelRatio, 128 / Math.max(width, height));
    [canvas.width, canvas.height] = [width, height];
    canvas.getContext('2d').putImageData(new ImageData(new Uint8ClampedArray(bytes.slice(13)), width, height), 0, 0);
    const small = document.createElement('canvas');
    [small.width, small.height] = [width, height].map((side) => Math.max(1, Math.round(side * scale)));
    small.getContext('2d').drawImage(canvas, 0, 0, small.width, small.height);
    const [hotX, hotY] = [x, y].map((at) => Math.floor(at * scale));
    this.shapes.set(view.getUint32(1), `url(${small.toDataURL()}) ${hotX} ${hotY}, default`);
    if (this.shapes.size > 128) this.shapes.delete(this.shapes.keys().next().value);
    this.drawPointer();
  }

  tell(...bytes) {
    if (this.sure.readyState === 'open') this.sure.send(new Uint8Array(bytes));
  }

  input(bytes, movement) {
    this.outbox.push(bytes, movement);
    this.outbox.flush(this.roundTrip);
  }

  key(code, down) {
    const scan = KEYS[code];
    if (scan === undefined) return false;
    this.input(Uint8Array.of(1, scan & 0xff, scan >> 8, down ? 1 : 0, 0));
    return true;
  }

  type(text) {
    for (const letter of text) {
      if (letter === '\n') {
        this.key('Enter', true);
        this.key('Enter', false);
      } else {
        const number = letter.codePointAt(0);
        this.input(Uint8Array.of(10, number >> 24, number >> 16, number >> 8, number));
      }
    }
  }

  letGo() {
    this.fingers.clear();
    this.input(Uint8Array.of(6, 0, 0, 0, 0));
  }

  /** Where that is in the picture, which may have bars around it. */
  place(event) {
    const video = $('picture'), box = video.getBoundingClientRect();
    const scale = Math.min(box.width / video.videoWidth, box.height / video.videoHeight) || 1;
    const part = (at, start, size, length) => clamp(((at - start - (size - length * scale) / 2) / (length * scale)) * 65535, 0, 65535);
    return [part(event.clientX, box.left, box.width, video.videoWidth || 1), part(event.clientY, box.top, box.height, video.videoHeight || 1)];
  }

  finger(event, phase) {
    if (phase === 0) {
      const taken = new Set(this.fingers.values());
      const free = [...Array(10).keys()].find((n) => !taken.has(n));
      if (free === undefined) return;
      this.fingers.set(event.pointerId, free);
    }
    const finger = this.fingers.get(event.pointerId);
    if (finger === undefined) return;
    const [x, y] = this.place(event);
    const bytes = new Uint8Array(5);
    bytes[0] = 11;
    new DataView(bytes.buffer).setUint32(1, ((finger << 28) | (phase << 26) | ((x >> 3) << 13) | (y >> 3)) >>> 0);
    const same = (old, now) => old[1] >> 2 === now[1] >> 2 && replace(old, now);
    this.input(bytes, phase === 1 && same);
    if (phase > 1) this.fingers.delete(event.pointerId);
  }

  move(event) {
    if (document.pointerLockElement) {
      const [x, y] = [event.movementX, event.movementY].map((by) => clamp(by, -32767, 32767));
      if (x || y) this.input(pair(4, x, y), add);
    } else {
      this.input(pair(3, ...this.place(event)), replace);
    }
  }

  button(event, down) {
    const button = [1, 3, 2, 4, 5][event.button];
    if (!button) return;
    if (!document.pointerLockElement) this.input(pair(3, ...this.place(event)), replace);
    this.input(Uint8Array.of(2, button, down ? 1 : 0, 0, 0));
  }

  wheel(event) {
    // Most browsers report 100 or 120 pixels for one notch, which is 120 here.
    const unit = event.deltaMode === 1 ? 40 : event.deltaMode === 2 ? 800 : 1.2;
    const turn = (horizontal, by) => {
      const delta = clamp(by, -32767, 32767);
      if (delta) this.input(pair(5, horizontal << 8, delta));
    };
    turn(0, -event.deltaY * unit);
    turn(1, event.deltaX * unit);
  }
}

const ask = (path, body = '') => fetch(path, { method: 'POST', body, headers: { 'X-Tether': '1', 'Content-Type': 'text/plain' } });

function words(text, isProblem = false) {
  $('words').textContent = text;
  $('words').classList.toggle('problem', isProblem);
}

let hideToast = 0;
function toast(text) {
  $('toast').textContent = text;
  $('toast').hidden = false;
  clearTimeout(hideToast);
  hideToast = setTimeout(() => { $('toast').hidden = true; }, 8000);
}

function stage(playing) {
  $('door').hidden = playing;
  $('play').hidden = !playing;
}

const knows = (mime) => RTCRtpReceiver.getCapabilities('video').codecs.some((codec) => codec.mimeType.toLowerCase() === mime);

async function connect(codec = knows('video/h265') ? 'h265' : 'h264', tries = 0) {
  if (show) return;
  $('again').hidden = true;
  $('code').hidden = true;
  words('Connecting');
  const mine = show = new Show(codec);
  try {
    const result = await mine.start();
    if (show !== mine) return;
    if (result === 'unpaired') {
      mine.close();
      show = null;
      words('');
      $('code').hidden = false;
      $('pin').focus();
      return;
    }
    words('');
    stage(true);
    $('picture').focus();
  } catch (error) {
    if (show !== mine) return;
    mine.close();
    show = null;
    if (tries > 0) {
      setTimeout(() => connect(codec, tries - 1), 1000);
      return;
    }
    stage(false);
    words(error instanceof TypeError ? NO_ANSWER : error.message, true);
    $('again').hidden = false;
  }
}

function ended(why, again) {
  $('menu').open = false;
  $('hear').hidden = true;
  stage(false);
  if (again) {
    connect(undefined, 10);
  } else {
    words(why || 'Disconnected.', !!why);
    $('again').hidden = false;
  }
}

function browserName() {
  const agent = navigator.userAgent;
  const find = (all) => (all.find(([, sign]) => agent.includes(sign)) || ['A browser'])[0];
  const browser = find([['Edge', 'Edg'], ['Opera', 'OPR'], ['Samsung Internet', 'SamsungBrowser'], ['Firefox', 'Firefox'], ['Chrome', 'Chrome'], ['Safari', 'Safari']]);
  const system = [['Android', 'Android'], ['iPhone', 'iPhone'], ['iPad', 'iPad'], ['Windows', 'Windows'], ['ChromeOS', 'CrOS'], ['Mac', 'Mac OS'], ['Linux', 'Linux']].find(([, sign]) => agent.includes(sign));
  return `${browser}${system ? ` on ${system[0]}` : ''}`;
}

/** How often this screen shows a new picture. */
function measureRefresh() {
  return new Promise((done) => {
    const times = [];
    const next = (time) => {
      times.push(time);
      if (times.length < 20) requestAnimationFrame(next);
      else {
        const gaps = times.slice(1).map((t, n) => t - times[n]).sort((a, b) => a - b);
        done(clamp(1000 / (gaps[gaps.length >> 1] || 17), 30, 120));
      }
    };
    requestAnimationFrame(next);
    // A page in the background gets none.
    setTimeout(() => done(60), 1500);
  });
}

function listen() {
  const picture = $('picture');
  const on = (target, name, act) => target.addEventListener(name, (event) => show && !$('play').hidden && act(event), { passive: false });
  // Where the browser has it, this one does not wait for the next picture.
  on(picture, 'onpointerrawupdate' in window ? 'pointerrawupdate' : 'pointermove', (event) => {
    if (event.pointerType !== 'touch') show.move(event);
  });
  on(picture, 'pointermove', (event) => {
    if (event.pointerType === 'touch') show.touch ? show.finger(event, 1) : show.move(event);
  });
  on(picture, 'pointerdown', (event) => {
    event.preventDefault();
    picture.focus();
    $('menu').open = false;
    if (event.pointerType === 'touch' && show.touch) return show.finger(event, 0);
    if (!show.pointer.visible && !document.pointerLockElement && event.pointerType === 'mouse') {
      // Programs that hide the pointer want movements. Older browsers know no options here.
      Promise.resolve(picture.requestPointerLock?.({ unadjustedMovement: true })).catch(() => picture.requestPointerLock());
    } else {
      picture.setPointerCapture(event.pointerId);
    }
    return show.button(event, true);
  });
  // With one button held, browsers report others as movements.
  on(picture, 'mousedown', (event) => { event.preventDefault(); if (event.buttons & (event.buttons - 1)) show.button(event, true); });
  on(picture, 'mouseup', (event) => { event.preventDefault(); if (event.buttons) show.button(event, false); });
  on(picture, 'pointerup', (event) => (event.pointerType === 'touch' && show.touch ? show.finger(event, 2) : show.button(event, false)));
  on(picture, 'pointercancel', (event) => (show.fingers.has(event.pointerId) ? show.finger(event, 3) : show.letGo()));
  on(picture, 'wheel', (event) => { event.preventDefault(); show.wheel(event); });
  on(picture, 'contextmenu', (event) => event.preventDefault());
  for (const target of [picture, $('typing')]) {
    for (const [name, down] of [['keydown', true], ['keyup', false]]) {
      on(target, name, (event) => {
        // A phone's keyboard gives no codes, and its text comes below.
        if (event.isComposing || !event.code) return;
        if (show.key(event.code, down)) event.preventDefault();
      });
    }
  }
  on($('typing'), 'beforeinput', (event) => {
    if (event.inputType === 'deleteContentBackward') {
      show.key('Backspace', true);
      show.key('Backspace', false);
    } else if (event.inputType === 'insertLineBreak') {
      show.type('\n');
    } else if (!event.isComposing && event.data) {
      show.type(event.data);
    } else {
      return;
    }
    event.preventDefault();
  });
  on($('typing'), 'compositionend', (event) => {
    show.type(event.data);
    event.target.value = '';
  });
  // Another code was opened in this same window.
  window.addEventListener('hashchange', () => location.reload());
  window.addEventListener('blur', () => show?.letGo());
  document.addEventListener('visibilitychange', () => document.hidden && show?.letGo());
  window.addEventListener('pagehide', () => show?.close());

  $('code').addEventListener('submit', async (event) => {
    event.preventDefault();
    const answer = await ask('/pair', `${$('pin').value}\n${browserName()}\n${$('remember').checked ? 1 : 0}`).catch(() => null);
    $('pin').value = '';
    if (answer?.ok) connect();
    else words((await answer?.text()) || NO_ANSWER, true);
  });
  $('again').addEventListener('click', () => connect());
  $('hear').addEventListener('click', () => $('sound').play().then(() => { $('hear').hidden = true; }));
  $('full').addEventListener('click', async () => {
    if (document.fullscreenElement) return document.exitFullscreen();
    await $('play').requestFullscreen();
    // So that the Windows key and Alt+Tab reach the PC too.
    await navigator.keyboard?.lock?.().catch(() => {});
    return $('picture').focus();
  });
  // iPhones have none.
  $('full').hidden = !document.fullscreenEnabled;
  $('keys').addEventListener('click', () => { $('menu').open = false; $('typing').focus(); });
  $('screen').addEventListener('click', () => show?.tell(SHOW, (show.displays.shown + 1) % show.displays.count));
  $('stop').addEventListener('click', () => show?.end('', false));
  $('leave').addEventListener('click', async () => {
    if (!confirm('Unpair this browser? It then needs a new code from the PC.')) return;
    show?.end('', false);
    await ask('/leave');
    location.reload();
  });
}

(async () => {
  listen();
  const pin = location.hash.slice(1);
  if (!('RTCPeerConnection' in window)) return words('This browser cannot show the PC. Try a newer one.', true);
  if (/^\d{6}$/.test(pin)) {
    // It works once, so it need not stay in the address.
    history.replaceState(null, '', '/');
    $('pin').value = pin;
    $('code').hidden = false;
    $('code').querySelector('.main').focus();
    refresh = await measureRefresh();
    return undefined;
  }
  refresh = await measureRefresh();
  return connect();
})();
