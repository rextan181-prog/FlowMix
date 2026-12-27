import type { CSSProperties } from "react";
import type { MascotPose } from "../lib/mascotPhysics";
import atlas from "./assets/kitten-atlas.webp";
import yarn from "./assets/yarn.webp";
import sheet from "./assets/kitten-frames.json";

type Frame = keyof typeof sheet.frames;
const WALK: readonly Frame[] = ["walk1", "walk2", "walk3", "walk4"];
const RUN: readonly Frame[] = ["runB", "runA"];
function cycle(frames: readonly Frame[], phase: number): Frame {
  return frames[Math.min(frames.length - 1, Math.max(0, Math.floor(phase * frames.length)))];
}
function sprite(frame: Frame): CSSProperties {
  const idx = sheet.frames[frame];
  const col = idx % sheet.columns, row = Math.floor(idx / sheet.columns);
  return {
    backgroundImage: "url(" + atlas + ")",
    backgroundSize: (sheet.columns * 100) + "% " + (sheet.rows * 100) + "%",
    backgroundPosition: (col * 100 / (sheet.columns - 1)) + "% " + (row * 100 / (sheet.rows - 1)) + "%",
  };
}
interface CatArtProps {
  pose: MascotPose;
  phase: number;
  speed: number;
  ballElevation: number;
  interacting: boolean;
  moving: boolean;
  animated: boolean;
  petting: boolean;
}
/** Original pre-rendered 3D kitten frames, not a live skeleton or WebGL model.
 * Gait follows actual distance phase; look variants only replace the head/body
 * pose while stopped. All frames share one local transparent texture. */
export function CatArt({ pose, phase, speed, ballElevation, interacting, moving, animated, petting }: CatArtProps) {
  let frame: Frame = "idle";
  if (animated) {
    switch (pose) {
      case "run": frame = speed < 145 ? cycle(WALK, phase) : cycle(RUN, phase); break;
      case "jump": frame = ballElevation > 0.85 ? "jump" : "pounce"; break;
      case "play": frame = phase < 0.35 || phase > 0.69 ? "play" : "pounce"; break;
      case "sleep": frame = phase < 0.25 ? "lookDown" : phase < 0.55 ? "play" : "sleep"; break;
      case "idle":
        frame = interacting ? (ballElevation > 0.7 ? "lookUp" : ballElevation < 0.35 ? "lookDown" : "relaxed") : "idle";
        break;
    }
  }
  if (animated && petting) frame = "relaxed";
  const blink = animated && !petting && pose === "idle" && frame === "idle";
  return <span className="fm-cat-art" aria-hidden="true" data-pose={pose} data-frame={frame}
    data-active={moving ? "yes" : "no"} data-idle-blink={blink ? "yes" : "no"} data-petting={petting ? "yes" : "no"}>
    <span className="fm-cat-base fm-cat-sprite" style={sprite(frame)}/>
    {blink && <span className="fm-cat-blink fm-cat-sprite" style={sprite("blink")}/>}
    {petting && <span className="fm-cat-pet-blink fm-cat-sprite" style={sprite("blink2")}/>}
  </span>;
}
export function YarnArt() {
  return <img className="fm-yarn-art" src={yarn} alt="" draggable={false} aria-hidden="true"/>;
}
