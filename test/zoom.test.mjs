import test from 'node:test';
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { EventEmitter } from 'node:events';

const installZoomShortcuts = createRequire(import.meta.url)('../desktop/zoom.cjs');

test('zoom shortcuts handle unshifted plus, shifted plus, numpad and reset', () => {
  const contents = new EventEmitter();
  let level = 0;
  contents.getZoomLevel = () => level;
  contents.setZoomLevel = (value) => (level = value);
  installZoomShortcuts(contents);
  const press = (input) => {
    let prevented = false;
    contents.emit(
      'before-input-event',
      { preventDefault: () => (prevented = true) },
      { type: 'keyDown', control: true, ...input },
    );
    return prevented;
  };
  for (const input of [
    { code: 'Equal', key: '=' },
    { code: 'Equal', key: '+', shift: true },
    { code: 'NumpadAdd', key: '+' },
  ]) {
    assert.equal(press(input), true);
  }
  assert.equal(level, 3);
  press({ code: 'Minus', key: '-' });
  press({ code: 'NumpadSubtract', key: '-' });
  assert.equal(level, 1);
  press({ code: 'Digit0', key: '0' });
  assert.equal(level, 0);
  press({ code: 'Equal', key: '=' });
  press({ code: 'Numpad0', key: '0' });
  assert.equal(level, 0);
  // Physical keys also work when the active layout reports different characters.
  press({ code: 'Equal', key: 'custom-layout-key' });
  assert.equal(level, 1);
  for (const input of [
    { code: 'Equal', key: '=', control: false },
    { code: 'Equal', key: '=', alt: true },
    { code: 'Equal', key: '=', type: 'keyUp' },
    { code: 'KeyF', key: 'f' },
  ]) {
    assert.equal(press(input), false);
    assert.equal(level, 1);
  }
  for (let i = 0; i < 20; i++) press({ code: 'Equal', key: '=' });
  assert.equal(level, 5);
  for (let i = 0; i < 20; i++) press({ code: 'Minus', key: '-' });
  assert.equal(level, -5);
});
