import * as THREE from 'three';
import type { InputState } from './player';

/** Desktop (WASD + pointer lock) and touch (left stick, right-half swipe look, flashlight button). */
export class Input {
  state: InputState = { move: new THREE.Vector2(), run: false, lookDX: 0, lookDY: 0 };
  keys = new Set<string>();
  locked = false;
  touchMode = false;
  onToggleLight: () => void = () => {};
  onFirstGesture: () => void = () => {};
  private stickId: number | null = null;
  private stickOrigin = new THREE.Vector2();
  private stickVec = new THREE.Vector2();
  private lookId: number | null = null;
  private lookLast = new THREE.Vector2();
  private gestured = false;
  private stickEl: HTMLElement;
  private knobEl: HTMLElement;
  mouseSens = 0.0022;
  touchSens = 0.0055;

  constructor(private canvas: HTMLCanvasElement, ui: HTMLElement) {
    this.stickEl = ui.querySelector('#stick') as HTMLElement;
    this.knobEl = ui.querySelector('#knob') as HTMLElement;
    const lightBtn = ui.querySelector('#lightBtn') as HTMLElement;

    const gesture = () => {
      if (!this.gestured) {
        this.gestured = true;
        this.onFirstGesture();
      }
    };

    addEventListener('keydown', (e) => {
      gesture();
      this.keys.add(e.code);
      if (e.code === 'KeyF' && !e.repeat) this.onToggleLight();
    });
    addEventListener('keyup', (e) => this.keys.delete(e.code));
    addEventListener('blur', () => this.keys.clear());

    // the "click to start" overlay sits above the canvas
    const startEl = document.getElementById('start');
    startEl?.addEventListener('touchstart', (e) => {
      e.preventDefault();
      this.touchMode = true;
      document.body.classList.add('touch');
      gesture();
    }, { passive: false });
    startEl?.addEventListener('click', () => {
      gesture();
      if (!this.touchMode && !this.locked) canvas.requestPointerLock?.();
    });
    canvas.addEventListener('click', () => {
      gesture();
      if (!this.touchMode && !this.locked) canvas.requestPointerLock?.();
    });
    document.addEventListener('pointerlockchange', () => {
      this.locked = document.pointerLockElement === canvas;
      document.body.classList.toggle('locked', this.locked);
    });
    addEventListener('mousemove', (e) => {
      if (!this.locked) return;
      this.state.lookDX += e.movementX * this.mouseSens;
      this.state.lookDY += e.movementY * this.mouseSens;
    });

    // ---- touch ----
    const onStart = (e: TouchEvent) => {
      this.touchMode = true;
      document.body.classList.add('touch');
      gesture();
      for (const t of Array.from(e.changedTouches)) {
        if (t.clientX < innerWidth * 0.5 && this.stickId === null) {
          this.stickId = t.identifier;
          this.stickOrigin.set(t.clientX, t.clientY);
          this.stickVec.set(0, 0);
          this.stickEl.style.display = 'block';
          this.stickEl.style.left = t.clientX + 'px';
          this.stickEl.style.top = t.clientY + 'px';
          this.knobEl.style.transform = 'translate(-50%,-50%)';
        } else if (this.lookId === null) {
          this.lookId = t.identifier;
          this.lookLast.set(t.clientX, t.clientY);
        }
      }
      e.preventDefault();
    };
    const onMove = (e: TouchEvent) => {
      for (const t of Array.from(e.changedTouches)) {
        if (t.identifier === this.stickId) {
          const R = 55;
          this.stickVec.set(t.clientX - this.stickOrigin.x, t.clientY - this.stickOrigin.y);
          if (this.stickVec.length() > R) this.stickVec.setLength(R);
          this.knobEl.style.transform = `translate(calc(-50% + ${this.stickVec.x}px), calc(-50% + ${this.stickVec.y}px))`;
        } else if (t.identifier === this.lookId) {
          this.state.lookDX += (t.clientX - this.lookLast.x) * this.touchSens;
          this.state.lookDY += (t.clientY - this.lookLast.y) * this.touchSens;
          this.lookLast.set(t.clientX, t.clientY);
        }
      }
      e.preventDefault();
    };
    const onEnd = (e: TouchEvent) => {
      for (const t of Array.from(e.changedTouches)) {
        if (t.identifier === this.stickId) {
          this.stickId = null;
          this.stickVec.set(0, 0);
          this.stickEl.style.display = 'none';
        } else if (t.identifier === this.lookId) this.lookId = null;
      }
    };
    canvas.addEventListener('touchstart', onStart, { passive: false });
    canvas.addEventListener('touchmove', onMove, { passive: false });
    canvas.addEventListener('touchend', onEnd);
    canvas.addEventListener('touchcancel', onEnd);
    lightBtn.addEventListener('touchstart', (e) => {
      e.preventDefault();
      e.stopPropagation();
      gesture();
      this.onToggleLight();
    }, { passive: false });
    lightBtn.addEventListener('click', () => this.onToggleLight());
  }

  /** Called once per frame; returns state and resets look deltas. */
  poll(): InputState {
    const s = this.state;
    const k = this.keys;
    let x = 0, y = 0;
    if (k.has('KeyW') || k.has('ArrowUp')) y += 1;
    if (k.has('KeyS') || k.has('ArrowDown')) y -= 1;
    if (k.has('KeyD') || k.has('ArrowRight')) x += 1;
    if (k.has('KeyA') || k.has('ArrowLeft')) x -= 1;
    s.run = k.has('ShiftLeft') || k.has('ShiftRight');
    if (this.stickId !== null) {
      const R = 55;
      x = this.stickVec.x / R;
      y = -this.stickVec.y / R;
      s.run = Math.hypot(x, y) > 0.95;
    }
    s.move.set(x, y);
    if (s.move.length() > 1) s.move.normalize();
    return s;
  }

  consumeLook() {
    this.state.lookDX = 0;
    this.state.lookDY = 0;
  }
}
