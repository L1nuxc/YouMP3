import test from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import register from '../desktop/window-controls.cjs';

test('desktop caption actions are restricted to the main frame and reflect native maximize events', () => {
  let handler,
    maximized = false;
  const calls = [],
    updates = [],
    mainFrame = {};
  const win = Object.assign(new EventEmitter(), {
    isDestroyed: () => false,
    isMaximized: () => maximized,
    webContents: { mainFrame, send: (...args) => updates.push(args) },
    minimize: () => calls.push('minimize'),
    maximize: () => {
      maximized = true;
      win.emit('maximize');
    },
    unmaximize: () => {
      maximized = false;
      win.emit('unmaximize');
    },
    close: () => calls.push('close'),
  });
  const ipc = {
    handle: (name, fn) => {
      assert.equal(name, 'window-control');
      handler = fn;
    },
    removeHandler: (name) => {
      assert.equal(name, 'window-control');
      handler = null;
    },
  };
  register(win, ipc, (event) => assert.equal(event.sender, win.webContents));
  const event = { sender: win.webContents, senderFrame: mainFrame };
  assert.throws(() => handler({ ...event, senderFrame: {} }, 'close'));
  assert.throws(() => handler(event, 'destroy'));
  assert.equal(handler(event, 'state'), false);
  handler(event, 'minimize');
  handler(event, 'maximize');
  assert.equal(handler(event, 'state'), true);
  handler(event, 'maximize');
  handler(event, 'close');
  assert.deepEqual(updates, [
    ['window-maximized', true],
    ['window-maximized', false],
  ]);
  assert.deepEqual(calls, ['minimize', 'close']);
  win.emit('closed');
  assert.equal(handler, null);
});
