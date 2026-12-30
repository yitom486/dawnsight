import type { CSSProperties } from "react";
import type { AssFrame, AssLine, AssRun } from "@dawnsight/contracts";
import type { CaptionStyle } from "../trackStore";

// The native renderer aspect-fits the video inside the surface. The outer
// size container includes black bars; the inner one uses only picture pixels.
const percent = (n: number, max: number) => (100 * n) / max;
const rgba = (n: number) => "#" + (n >>> 0).toString(16).padStart(8, "0");

function runStyle(run: AssRun, height: number, scale: number): CSSProperties {
  const size = percent(run.size ?? height * 0.046, height) * scale;
  const stroke = Math.min(2, percent(run.outline, height));
  const shadow = Math.min(3, percent(run.shadow, height));
  const decoration = [run.underline && "underline", run.strikeout && "line-through"].filter(Boolean);
  return {
    fontFamily: run.font && /^[\p{L}\p{N} ._+-]{1,128}$/u.test(run.font)
      ? '"' + run.font + '", sans-serif' : "sans-serif",
    fontSize: 'clamp(10px, ' + Math.min(size, 35) + 'cqh, 256px)',
    fontWeight: run.bold ? 700 : 400,
    fontStyle: run.italic ? "italic" : "normal",
    textDecorationLine: decoration.join(" ") || "none",
    color: rgba(run.color),
    paintOrder: "stroke fill",
    WebkitTextStroke: (stroke * 2) + "cqh " + rgba(run.outlineColor),
    textShadow: shadow ? shadow + "cqh " + shadow + "cqh " + rgba(run.shadowColor) : "none",
  };
}

function anchor(line: AssLine, frame: AssFrame, caption: CaptionStyle): CSSProperties {
  const col = (line.alignment - 1) % 3;
  const row = Math.floor((line.alignment - 1) / 3);
  const style: CSSProperties = {
    position: "absolute",
    textAlign: (["left", "center", "right"] as const)[col],
    alignItems: ["flex-start", "center", "flex-end"][col],
    display: "flex",
    flexDirection: row === 0 ? "column-reverse" : "column",
  };
  if (line.position) {
    return {
      ...style,
      width: "max-content", maxWidth: "100%",
      left: percent(line.position.x, frame.width) + "%",
      top: percent(line.position.y, frame.height) + "%",
      transform: "translate(" + (-col * 50) + "%, " + ((row - 2) * 50) + "%)",
    };
  }
  style.left = percent(line.left, frame.width) + "%";
  style.right = percent(line.right, frame.width) + "%";
  const margin = percent(line.vertical, frame.height);
  if (row === 2) style.top = margin + "%";
  if (row === 1) {
    style.top = "50%";
    style.transform = "translateY(-50%)";
  }
  if (row === 0) {
    const bottom = caption.position === "high" ? 16 : caption.position === "low" ? 3 : margin;
    style.bottom = "max(" + bottom + "%, calc(var(--player-bar-clearance,0px) + var(--preview-clearance,0px)))";
  }
  return style;
}

// Ignore invalid rich data atomically. Never render part of a bilingual frame,
// or feed font labels, override tags or subtitle text to an HTML parser.
function valid(frame: AssFrame, plain: string[]): boolean {
  if (![frame.width, frame.height, frame.videoAspect].every((n) => Number.isFinite(n) && n > 0)
    || !Array.isArray(frame.lines) || frame.lines.length !== plain.length || plain.length > 64) return false;
  const counts = new Map<string, number>();
  for (const text of plain) counts.set(text, (counts.get(text) ?? 0) + 1);
  let remaining = 512;
  for (const line of frame.lines) {
    if (!line || !Number.isInteger(line.alignment) || line.alignment < 1 || line.alignment > 9
      || ![line.layer, line.opacity, line.left, line.right, line.vertical].every(Number.isFinite)
      || line.opacity < 0 || line.opacity > 1 || !Array.isArray(line.runs)
      || (line.position && ![line.position.x, line.position.y].every(Number.isFinite))) return false;
    remaining -= line.runs.length;
    if (remaining < 0 || !line.runs.every((r: AssRun) => r && typeof r.text === "string"
      && [r.color, r.shadowColor, r.outlineColor, r.outline, r.shadow, r.size ?? 1].every(Number.isFinite)
      && (r.font == null || typeof r.font === "string"))) return false;
    const text = line.runs.map((r: AssRun) => r.text).join("");
    const count = counts.get(text);
    if (!count) return false;
    counts.set(text, count - 1);
  }
  return true;
}

export function renderAss(frame: AssFrame | null, plain: string[], caption: CaptionStyle) {
  if (!frame || caption.useAss === false || !valid(frame, plain)) return null;
  if (typeof CSS !== "undefined" && CSS.supports && !CSS.supports("width", "1cqh")) return null;
  const scale = caption.size === "large" ? 1.24 : caption.size === "small" ? 0.8 : 1;
  // Stack simultaneous unpositioned lines with the same margins. Positioned
  // signs have independent anchors. Input order already accounts for ReadOrder.
  const groups = new Map<string, AssLine[]>();
  frame.lines.forEach((line, i) => {
    const key = line.position ? "p" + i :
      [line.layer, line.alignment, line.left, line.right, line.vertical].join("/");
    const group = groups.get(key);
    if (group) group.push(line);
    else groups.set(key, [line]);
  });
  return (
    <div data-slot="subtitle-overlay" data-renderer="ass"
      style={{
        position: "absolute", inset: 0, margin: "auto", overflow: "hidden", containerType: "size",
        width: "min(100cqw, " + (100 * frame.videoAspect) + "cqh)",
        height: "min(100cqh, " + (100 / frame.videoAspect) + "cqw)",
      }}>
      {Array.from(groups, ([key, group]) => (
        <div key={key} style={anchor(group[0], frame, caption)}>
          {group.map((line, i) => (
            <p key={i} onClick={(e) => e.stopPropagation()}
              className="pointer-events-auto max-w-full select-text whitespace-pre-wrap break-words"
              style={{
                margin: 0, opacity: line.opacity, lineHeight: 1.16, fontSize: 0,
                background: caption.background ? "var(--ass-caption-bg, rgb(0 0 0 / 65%))" : undefined,
              }}>
              {line.runs.map((run, j) => (
                <span key={j} style={runStyle(run, frame.height, scale)}>{run.text}</span>
              ))}
            </p>
          ))}
        </div>
      ))}
    </div>
  );
}
