// Runs the wasm solver off the main thread. Messages: {id, type: 'generate'|'render'|'decode', ...}.
import init, { generate, render, decode_at } from './pkg/qrdial_web.js';

const ready = init();

self.onmessage = async ({ data }) => {
  await ready;
  const { id, type } = data;
  try {
    if (type === 'generate') {
      const json = generate(JSON.stringify(data.params), (ev) => self.postMessage({ id, progress: JSON.parse(ev) }));
      self.postMessage({ id, result: JSON.parse(json) });
    } else if (type === 'render') {
      const buf = render(data.model, data.angle, data.ppm, data.parts);
      self.postMessage({ id, result: buf }, [buf.buffer]);
    } else if (type === 'decode') {
      self.postMessage({ id, result: JSON.parse(decode_at(data.model, data.angle)) });
    }
  } catch (e) {
    self.postMessage({ id, error: String(e && e.message ? e.message : e) });
  }
};
