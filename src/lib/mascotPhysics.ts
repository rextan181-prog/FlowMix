/** Pure, event-driven mascot physics in pane-local CSS pixels. No clocks, DOM, IPC or audio. */
export interface MascotBounds {
  readonly width: number;
  readonly height: number;
  readonly floorY: number;
  readonly ballRadius?: number;
  readonly catWidth?: number;
  /** Height above the cat's feet anchor. */
  readonly catHeight?: number;
}

export type MascotPose = "idle" | "run" | "jump" | "play" | "sleep";
export type EffectiveMascotBounds = Required<MascotBounds>;
export interface YarnState {
  readonly x: number;
  readonly y: number;
  readonly vx: number;
  readonly vy: number;
  readonly rotation: number;
}
interface Point {
  readonly x: number;
  readonly y: number;
}
interface Sample extends Point {
  readonly timeMs: number;
}
export interface CatState {
  readonly x: number;
  /** Feet Y, not the sprite center. */
  readonly y: number;
  readonly vx: number;
  readonly vy: number;
  readonly facing: -1 | 1;
  readonly pose: MascotPose;
  /** Run [0,1) by distance; finite play/curl [0,1], sleeping holds phase 1. */
  readonly phase: number;
  readonly lastJumpTarget: Point | null;
}
export interface YarnDrag {
  readonly pointerId: number;
  readonly offsetX: number;
  readonly offsetY: number;
  readonly pointerX: number;
  readonly pointerY: number;
  readonly samples: readonly Sample[];
}
export type MascotAction =
  | { readonly kind: "bat"; readonly elapsedMs: number; readonly struck: boolean }
  | { readonly kind: "curl"; readonly elapsedMs: number };

export interface MascotSleepRequest {
  readonly token: number;
  readonly delayMs: number;
}

export interface MascotScene {
  readonly bounds: EffectiveMascotBounds;
  readonly active: boolean;
  readonly engaged: boolean;
  readonly ball: YarnState;
  readonly cat: CatState;
  readonly drag: YarnDrag | null;
  /** One short bat opportunity per completed user interaction. */
  readonly batAvailable: boolean;
  readonly action: MascotAction | null;
  /** Invalidates a one-shot sleep wake on every geometry/activity/gesture transition. */
  readonly idleToken: number;
}

const BALL_GRAVITY = 1150;
const CAT_GRAVITY = 1450;
const MAX_THROW_SPEED = 1200;
const MAX_CAT_SPEED = 210;
const CAT_ACCELERATION = 1100;
const FLOOR_RESTITUTION = 0.62;
const WALL_RESTITUTION = 0.7;
const CEILING_RESTITUTION = 0.5;
const FLOOR_STOP_SPEED = 42;
const ROLL_STOP_SPEED = 5;
const MAX_STEP_MS = 64;
const SUBSTEP_MS = 1000 / 120;
const THROW_WINDOW_MS = 80;
const STALE_THROW_MS = 100;
const BAT_DURATION_MS = 480;
const BAT_CONTACT_MS = 230;
const BAT_ROLL_SPEED = 112;
const SLEEP_IDLE_MS = 3200;
const CURL_DURATION_MS = 850;
const EPS = 0.001;

const clamp = (x: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, x));
function finiteDimension(x: number | undefined, fallback: number): number {
  return typeof x === "number" && Number.isFinite(x) ? clamp(x, 0, 16384) : fallback;
}
function normalizeBounds(input: MascotBounds): EffectiveMascotBounds {
  const width = finiteDimension(input.width, 0);
  const height = finiteDimension(input.height, 0);
  const floorY = clamp(finiteDimension(input.floorY, height), 0, height);
  return {
    width, height, floorY,
    ballRadius: Math.min(width / 2, floorY / 2, Math.max(1, finiteDimension(input.ballRadius, 9))),
    catWidth: Math.min(width, Math.max(1, finiteDimension(input.catWidth, 44))),
    catHeight: Math.min(floorY, Math.max(1, finiteDimension(input.catHeight, 30))),
  };
}
function usable(b: EffectiveMascotBounds): boolean {
  return b.width >= 4 && b.floorY >= 4 && b.ballRadius >= 1;
}
const floorBallY = (b: EffectiveMascotBounds) => b.floorY - b.ballRadius;
const ballX = (b: EffectiveMascotBounds, x: number) => clamp(x, b.ballRadius, b.width - b.ballRadius);
const ballY = (b: EffectiveMascotBounds, y: number) => clamp(y, b.ballRadius, floorBallY(b));
const catX = (b: EffectiveMascotBounds, x: number) => clamp(x, b.catWidth / 2, b.width - b.catWidth / 2);
const catY = (b: EffectiveMascotBounds, y: number) => clamp(y, b.catHeight, b.floorY);
const onFloor = (b: EffectiveMascotBounds, ball: YarnState) =>
  ball.y >= floorBallY(b) - EPS && ball.vy === 0;
const catGrounded = (b: EffectiveMascotBounds, cat: CatState) =>
  cat.y >= b.floorY - EPS && cat.vy === 0;
const wrap = (value: number, period: number) => ((value % period) + period) % period;

function capVelocity(x: number, y: number): Point {
  if (!Number.isFinite(x) || !Number.isFinite(y)) return { x: 0, y: 0 };
  const largest = Math.max(Math.abs(x), Math.abs(y));
  if (largest === 0) return { x: 0, y: 0 };
  const norm = Math.hypot(x / largest, y / largest);
  // Normalize before multiplying so even huge finite synthetic input stays finite.
  if (largest > MAX_THROW_SPEED / norm) {
    return { x: x / largest / norm * MAX_THROW_SPEED, y: y / largest / norm * MAX_THROW_SPEED };
  }
  return { x, y };
}

function rest(scene: MascotScene, active: boolean): MascotScene {
  const b = scene.bounds;
  const ball = { ...scene.ball, x: ballX(b, scene.ball.x), y: floorBallY(b), vx: 0, vy: 0 };
  const x = catX(b, scene.cat.x);
  const cat: CatState = {
    ...scene.cat, x, y: b.floorY, vx: 0, vy: 0,
    facing: ball.x < x ? -1 : 1, pose: "idle", phase: 0, lastJumpTarget: null,
  };
  return { ...scene, active, engaged: false, ball, cat, drag: null,
    batAvailable: false, action: null, idleToken: scene.idleToken + 1 };
}

export function createMascotScene(input: MascotBounds, active = false): MascotScene {
  const bounds = normalizeBounds(input);
  const x = ballX(bounds, bounds.width * 0.32);
  const ball: YarnState = { x, y: floorBallY(bounds), vx: 0, vy: 0, rotation: 0 };
  const cat: CatState = {
    x: catX(bounds, x - bounds.catWidth * 0.9 - bounds.ballRadius),
    y: bounds.floorY, vx: 0, vy: 0, facing: 1, pose: "idle", phase: 0, lastJumpTarget: null,
  };
  return { bounds, active, engaged: false, ball, cat, drag: null,
    batAvailable: false, action: null, idleToken: 1 };
}

/** Disable cancels both momentum and drag. Re-enable starts settled, not a catch-up. */
export function setMascotActive(scene: MascotScene, active: boolean): MascotScene {
  if (active === scene.active) return scene;
  return rest(scene, active);
}

/** Geometry changes never generate a throw. During pointer capture, adjust its offset. */
export function resizeMascotScene(scene: MascotScene, input: MascotBounds): MascotScene {
  const bounds = normalizeBounds(input);
  const previous = scene.bounds;
  if (Object.keys(bounds).every(key => bounds[key as keyof EffectiveMascotBounds] === previous[key as keyof EffectiveMascotBounds])) {
    return scene;
  }
  const groundedBall = onFloor(previous, scene.ball) && scene.drag === null;
  const groundedCat = catGrounded(previous, scene.cat);
  const x = ballX(bounds, scene.ball.x);
  const y = groundedBall ? floorBallY(bounds) : ballY(bounds, scene.ball.y);
  const ball = {
    ...scene.ball, x, y,
    vx: x === scene.ball.x ? scene.ball.vx : 0,
    vy: y === scene.ball.y && !groundedBall ? scene.ball.vy : 0,
  };
  const cx = catX(bounds, scene.cat.x);
  const cy = groundedCat ? bounds.floorY : catY(bounds, scene.cat.y);
  const cvx = cx === scene.cat.x ? scene.cat.vx : 0;
  const cvy = cy === scene.cat.y && !groundedCat ? scene.cat.vy : 0;
  const cat: CatState = {
    ...scene.cat, x: cx, y: cy, vx: cvx, vy: cvy,
    lastJumpTarget: null,
    pose: groundedCat && (scene.cat.pose === "sleep" || scene.cat.pose === "play")
      ? scene.cat.pose : cy < bounds.floorY - EPS || cvy !== 0 ? "jump" : cvx !== 0 ? "run" : "idle",
  };
  const oldDrag = scene.drag;
  const drag = oldDrag ? {
    ...oldDrag, offsetX: x - oldDrag.pointerX, offsetY: y - oldDrag.pointerY,
    samples: [{ x, y, timeMs: oldDrag.samples[oldDrag.samples.length - 1].timeMs }],
  } : null;
  const next = { ...scene, bounds, ball, cat, drag, idleToken: scene.idleToken + 1 };
  return !scene.active || !usable(bounds) ? rest(next, scene.active) : next;
}

function validPointer(pointerId: number, x: number, y: number, timeMs: number): boolean {
  return Number.isSafeInteger(pointerId) && pointerId >= 0 &&
    Number.isFinite(x) && Number.isFinite(y) && Number.isFinite(timeMs) && timeMs >= 0;
}
function rotate(ball: YarnState, newX: number, b: EffectiveMascotBounds): number {
  return b.ballRadius > EPS ?
    wrap(ball.rotation + (newX - ball.x) / b.ballRadius * 180 / Math.PI, 360) : ball.rotation;
}

/** An interrupted bat or curl becomes an awake, still cat immediately. */
function awakeCat(cat: CatState): CatState {
  return cat.pose === "play" || cat.pose === "sleep"
    ? { ...cat, pose: "idle", phase: 0, lastJumpTarget: null }
    : { ...cat, lastJumpTarget: null };
}

/** Petting never interrupts active yarn motion, a drag or a bat. A resting curl can be woken. */
export function canPetMascot(scene: MascotScene): boolean {
  return scene.active && usable(scene.bounds) && !scene.drag && catGrounded(scene.bounds, scene.cat) &&
    scene.cat.vx === 0 && (scene.cat.pose === "idle" || scene.cat.pose === "sleep") &&
    (scene.action?.kind === "curl" || !needsMascotFrame(scene));
}
export function petMascot(scene: MascotScene): MascotScene {
  if (!canPetMascot(scene)) return scene;
  return { ...scene, engaged: false, batAvailable: false, action: null,
    cat: awakeCat(scene.cat), idleToken: scene.idleToken + 1 };
}
/** Called only by the yarn hit target; the UI sets pointer capture after acceptance. */
export function beginYarnDrag(
  scene: MascotScene, pointerId: number, x: number, y: number, timeMs: number,
): MascotScene {
  if (!scene.active || !usable(scene.bounds) || scene.drag || !validPointer(pointerId, x, y, timeMs)) return scene;
  const ball = { ...scene.ball, vx: 0, vy: 0 };
  const drag: YarnDrag = {
    pointerId, offsetX: ball.x - x, offsetY: ball.y - y, pointerX: x, pointerY: y,
    samples: [{ x: ball.x, y: ball.y, timeMs }],
  };
  return { ...scene, engaged: true, drag, ball, cat: awakeCat(scene.cat),
    action: null, batAvailable: true, idleToken: scene.idleToken + 1 };
}

export function moveYarnDrag(
  scene: MascotScene, pointerId: number, x: number, y: number, timeMs: number,
): MascotScene {
  const drag = scene.drag;
  if (!scene.active || !drag || drag.pointerId !== pointerId || !validPointer(pointerId, x, y, timeMs)) return scene;
  const last = drag.samples[drag.samples.length - 1];
  if (timeMs < last.timeMs) return scene;
  const bx = ballX(scene.bounds, x + drag.offsetX);
  const by = ballY(scene.bounds, y + drag.offsetY);
  // Keep the 80ms sample window bounded even if hardware reports at unusually high rates.
  const samples = drag.samples.filter(s => s.timeMs < timeMs && s.timeMs >= timeMs - THROW_WINDOW_MS).slice(-15);
  samples.push({ x: bx, y: by, timeMs });
  const ball = { ...scene.ball, x: bx, y: by, vx: 0, vy: 0, rotation: rotate(scene.ball, bx, scene.bounds) };
  const b = scene.bounds;
  const cat = by > b.floorY - b.catHeight * 0.84 - b.ballRadius && scene.cat.lastJumpTarget
    ? { ...scene.cat, lastJumpTarget: null } : scene.cat;
  return { ...scene, engaged: true, ball, cat, drag: { ...drag, pointerX: x, pointerY: y, samples } };
}

export function releaseYarn(scene: MascotScene, pointerId: number, timeMs: number): MascotScene {
  const drag = scene.drag;
  if (!scene.active || !drag || drag.pointerId !== pointerId || !Number.isFinite(timeMs)) return scene;
  const first = drag.samples[0];
  const last = drag.samples[drag.samples.length - 1];
  if (timeMs < last.timeMs) return scene;
  const age = timeMs - last.timeMs;
  const interval = last.timeMs - first.timeMs;
  let v: Point = { x: 0, y: 0 };
  if (interval >= 1 && age < STALE_THROW_MS) {
    const factor = (1 - age / STALE_THROW_MS) * 1000 / interval;
    v = capVelocity((last.x - first.x) * factor, (last.y - first.y) * factor);
  }
  return { ...scene, drag: null, engaged: true, ball: { ...scene.ball, vx: v.x, vy: v.y },
    idleToken: scene.idleToken + 1 };
}

/** A real pointer cancellation drops, never throws. No stale momentum on hidden. */
export function cancelYarnDrag(scene: MascotScene, pointerId: number): MascotScene {
  if (!scene.drag || scene.drag.pointerId !== pointerId) return scene;
  return { ...scene, drag: null, engaged: scene.active, ball: { ...scene.ball, vx: 0, vy: 0 },
    batAvailable: false, idleToken: scene.idleToken + 1 };
}

/** Bounded explicit toss used by the pure simulation/tests; never steals a held pointer. */
export function throwYarn(scene: MascotScene, vx: number, vy: number): MascotScene {
  if (!scene.active || scene.drag || !usable(scene.bounds) || !Number.isFinite(vx) || !Number.isFinite(vy)) return scene;
  const v = capVelocity(vx, vy);
  return {
    ...scene, engaged: true, ball: { ...scene.ball, vx: v.x, vy: v.y },
    cat: awakeCat(scene.cat), action: null, batAvailable: true, idleToken: scene.idleToken + 1,
  };
}

interface AxisResult { p: number; v: number }
/** Swept bounded 1D collision, consuming the remainder of each small time step. */
function sweep(
  position: number, velocity: number, dt: number, lo: number, hi: number,
  restitutionLo: number, restitutionHi: number, settleHi = 0,
): AxisResult {
  if (hi - lo <= EPS) return { p: lo, v: 0 };
  let p = clamp(position, lo, hi);
  let v = velocity;
  let remaining = dt;
  for (let contact = 0; contact < 12; contact++) {
    if (remaining <= EPS * EPS || Math.abs(v) <= EPS) return { p, v: Math.abs(v) <= EPS ? 0 : v };
    const towardHigh = v > 0;
    const wall = towardHigh ? hi : lo;
    const hit = Math.max(0, (wall - p) / v);
    if (hit > remaining) return { p: clamp(p + v * remaining, lo, hi), v };
    p = wall;
    remaining -= hit;
    if (towardHigh && settleHi > 0 && Math.abs(v) <= settleHi) return { p, v: 0 };
    v *= -(towardHigh ? restitutionHi : restitutionLo);
  }
  // Degenerate, very narrow stage: discard residual energy rather than exceed its bounds.
  return { p, v: 0 };
}

function advanceBall(scene: MascotScene, dt: number): YarnState {
  const b = scene.bounds;
  const ball = scene.ball;
  if (scene.drag) return ball;
  const grounded = onFloor(b, ball);
  let vx = ball.vx * Math.exp(-(grounded ? 5.2 : 0.11) * dt);
  if (grounded && Math.abs(vx) < ROLL_STOP_SPEED) vx = 0;
  if (grounded && vx === 0) return ball.vx === 0 ? ball : { ...ball, vx: 0 };
  const a = sweep(ball.x, vx, dt, b.ballRadius, b.width - b.ballRadius, WALL_RESTITUTION, WALL_RESTITUTION);
  const v = grounded ? 0 : ball.vy + BALL_GRAVITY * dt;
  const z = sweep(ball.y, v, dt, b.ballRadius, floorBallY(b), CEILING_RESTITUTION, FLOOR_RESTITUTION, FLOOR_STOP_SPEED);
  return { x: a.p, y: z.p, vx: a.v, vy: z.v, rotation: rotate(ball, a.p, b) };
}

function targetX(scene: MascotScene): number {
  return catX(scene.bounds, scene.ball.x + (scene.drag ? 0 : scene.ball.vx * 0.12));
}
const chaseMargin = (b: EffectiveMascotBounds) => Math.max(2, b.catWidth * 0.48 + b.ballRadius * 0.65);

function wantsJump(scene: MascotScene): boolean {
  const b = scene.bounds;
  const c = scene.cat;
  const y = scene.ball.y;
  if (!catGrounded(b, c) || b.floorY - b.catHeight < 8 ||
      y > b.floorY - b.catHeight * 0.84 - b.ballRadius ||
      Math.abs(scene.ball.x - c.x) > b.catWidth * 0.82 + b.ballRadius) return false;
  const previous = c.lastJumpTarget;
  return !previous || Math.hypot(scene.ball.x - previous.x, y - previous.y) > Math.max(13, b.ballRadius * 1.65);
}

function approach(from: number, to: number, amount: number): number {
  return from < to ? Math.min(to, from + amount) : Math.max(to, from - amount);
}

function advanceCat(scene: MascotScene, dt: number): CatState {
  const b = scene.bounds;
  const c = scene.cat;
  const aim = targetX(scene);
  const diff = aim - c.x;
  const margin = chaseMargin(b);
  const distance = Math.max(0, Math.abs(diff) - margin);
  const desired = distance > EPS ? Math.sign(diff) * Math.min(MAX_CAT_SPEED, Math.max(22, distance * 8)) : 0;
  let vx = approach(c.vx, desired, CAT_ACCELERATION * dt);
  let x = catX(b, c.x + vx * dt);
  if (distance > EPS && (aim - x) * Math.sign(diff) < margin && Math.sign(vx) === Math.sign(diff)) {
    x = catX(b, aim - Math.sign(diff) * margin);
    vx = 0;
  }
  if ((x <= b.catWidth / 2 + EPS && vx < 0) || (x >= b.width - b.catWidth / 2 - EPS && vx > 0)) vx = 0;
  let y = c.y;
  let vy = c.vy;
  let lastJumpTarget = scene.ball.y > b.floorY - b.catHeight * 0.84 - b.ballRadius
    ? null : c.lastJumpTarget;
  const grounded = catGrounded(b, c);
  if (wantsJump(scene)) {
    const reach = Math.max(12, b.floorY - scene.ball.y - b.catHeight * 0.65);
    const jumpHeight = Math.min(110, b.floorY * 0.45, b.floorY - b.catHeight, reach);
    vy = -Math.sqrt(2 * CAT_GRAVITY * jumpHeight);
    lastJumpTarget = { x: scene.ball.x, y: scene.ball.y };
  }
  if (!grounded || vy < 0) {
    vy += CAT_GRAVITY * dt;
    y = catY(b, y + vy * dt);
    if (y <= b.catHeight + EPS && vy < 0) vy = 0;
    if (y >= b.floorY - EPS && vy >= 0) { y = b.floorY; vy = 0; }
  }
  const airborne = y < b.floorY - EPS || vy !== 0;
  const pose: MascotPose = airborne ? "jump" : Math.abs(vx) > EPS ? "run" : "idle";
  const facing = Math.abs(scene.ball.x - x) > 1 ? (scene.ball.x < x ? -1 : 1) : c.facing;
  const phase = !airborne ? wrap(c.phase + Math.abs(x - c.x) / Math.max(6, b.catWidth * 0.72), 1) : c.phase;
  return { x, y, vx, vy, facing, pose, phase, lastJumpTarget };
}

/** Paw contact may occur only once after the released yarn physically settles near the cat. */
function canBat(scene: MascotScene): boolean {
  const { bounds: b, ball, cat } = scene;
  return scene.batAvailable && !scene.drag && !scene.action &&
    onFloor(b, ball) && ball.vx === 0 && catGrounded(b, cat) && cat.vx === 0 &&
    Math.abs(targetX(scene) - cat.x) <= chaseMargin(b) + EPS &&
    Math.abs(ball.x - cat.x) <= b.catWidth * 0.82 + b.ballRadius;
}

function startBat(scene: MascotScene): MascotScene {
  const { ball, cat } = scene;
  const facing = ball.x < cat.x ? -1 : ball.x > cat.x ? 1 : cat.facing;
  return { ...scene, batAvailable: false,
    action: { kind: "bat", elapsedMs: 0, struck: false },
    cat: { ...cat, facing, pose: "play", phase: 0, vx: 0, vy: 0 } };
}

/** Finite animation stages. Only the single contact crossing imparts a small roll.
 * Ball motion still uses the original swept gravity/collision/friction solver. */
function advanceAction(scene: MascotScene, dt: number): MascotScene {
  const action = scene.action;
  if (!action) return scene;
  const { bounds: b, cat } = scene;
  const duration = action.kind === "bat" ? BAT_DURATION_MS : CURL_DURATION_MS;
  const elapsedMs = Math.min(duration, action.elapsedMs + dt * 1000);
  const phase = elapsedMs / duration;
  if (action.kind === "curl") {
    const done = elapsedMs >= duration;
    return { ...scene, engaged: !done, action: done ? null : { kind: "curl", elapsedMs },
      cat: { ...cat, pose: "sleep", phase, vx: 0, vy: 0, y: b.floorY } };
  }
  let ball = advanceBall(scene, dt);
  const struck = action.struck || elapsedMs >= BAT_CONTACT_MS;
  if (!action.struck && struck && onFloor(b, ball) && ball.vx === 0) {
    // At a wall we still roll into the bounded restitution solver. Never teleport
    // or invent a second impact, and never bypass the calibrated throw cap.
    const direction = ball.x < cat.x ? -1 : ball.x > cat.x ? 1 : cat.facing;
    ball = { ...ball, vx: direction * Math.min(BAT_ROLL_SPEED, MAX_THROW_SPEED), vy: 0 };
  }
  const done = elapsedMs >= duration;
  return { ...scene, ball, action: done ? null : { kind: "bat", elapsedMs, struck },
    cat: { ...cat, pose: done ? "idle" : "play", phase: done ? 0 : phase, vx: 0, vy: 0, y: b.floorY } };
}

/** The view must schedule no RAF if this is false. Mouse events or a single
 * visible idle sleep request may wake it later. No recurring timer lives here. */
export function needsMascotFrame(scene: MascotScene): boolean {
  if (!scene.active || !usable(scene.bounds)) return false;
  if (scene.action) return true;
  if (!scene.engaged) return false;
  const { bounds: b, ball, cat } = scene;
  return (!scene.drag && (!onFloor(b, ball) || ball.vx !== 0)) ||
    !catGrounded(b, cat) || cat.vx !== 0 ||
    Math.abs(targetX(scene) - cat.x) > chaseMargin(b) + EPS ||
    wantsJump(scene) || canBat(scene);
}

/**
 * A single one-shot sleep request, only when visibly active and motionless.
 * The view owns the delay and must clear it on any visibility/lifecycle change.
 * Capture the token and re-validate using current scene at callback time.
 */
export function getMascotSleepRequest(scene: MascotScene): MascotSleepRequest | null {
  if (!scene.active || !usable(scene.bounds) || scene.drag || scene.action ||
      scene.cat.pose !== "idle" || needsMascotFrame(scene)) return null;
  return { token: scene.idleToken, delayMs: SLEEP_IDLE_MS };
}

/** Begin a finite curl animation after the one-shot. Stale callbacks are no-ops. */
export function beginMascotSleep(scene: MascotScene, token: number): MascotScene {
  const request = getMascotSleepRequest(scene);
  if (!request || request.token !== token) return scene;
  return { ...scene, engaged: true, batAvailable: false, idleToken: scene.idleToken + 1,
    action: { kind: "curl", elapsedMs: 0 },
    cat: { ...scene.cat, pose: "sleep", phase: 0, vx: 0, vy: 0 } };
}

/**
 * Advances only actual active simulation time. A stalled frame is capped;
 * a native/page visibility stop must separately call setMascotActive(false).
 */
export function stepMascotScene(scene: MascotScene, elapsedMs: number): MascotScene {
  if (!Number.isFinite(elapsedMs) || elapsedMs <= 0 || !needsMascotFrame(scene)) return scene;
  const duration = Math.min(MAX_STEP_MS, elapsedMs);
  const count = Math.ceil(duration / SUBSTEP_MS);
  const dt = duration / count / 1000;
  let next = scene;
  for (let i = 0; i < count && needsMascotFrame(next); i++) {
    if (canBat(next)) next = startBat(next);
    if (next.action) {
      next = advanceAction(next, dt);
    } else {
      const ball = advanceBall(next, dt);
      const partial = { ...next, ball };
      next = { ...partial, cat: advanceCat(partial, dt) };
    }
  }
  if (!next.drag && next.engaged && !needsMascotFrame(next)) {
    return { ...next, engaged: false, batAvailable: false, idleToken: next.idleToken + 1 };
  }
  return next;
}
