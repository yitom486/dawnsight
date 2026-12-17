import { type Spend } from "@dawnsight/chat-ui/spend";
import { Channel, invoke } from "@tauri-apps/api/core";
import type { AgentProfilesHint } from "@/features/acp/types";
import type { SubtitleCandidate, SubtitleQuery } from "../api";

type Quote = { startMs: number; endMs: number; text: string };
export type Reference = {
  spend?: Spend;
  title: string;
  revision: string;
  quote: string;
  explanation: string;
};
export type Point = {
  reference?: Reference;
  idea: string;
  expansion: string | null;
  evidence: Quote[];
};
export type Sample = {
  startMs: number;
  endMs: number;
  observation: string;
  line?: number | null;
  followUp?: boolean;
  change?: boolean;
};
export type Target =
  | { kind: "summary" }
  | { kind: "point"; section: number; point: number }
  | { kind: "sample"; index: number };
export type Citation =
  | { kind: "quote"; section: number; point: number; quote: number }
  | { kind: "sample"; index: number };
export type StudyQuestion = {
  target: Target;
  question: string;
  review?: boolean;
  sequence?: boolean;
  sound?: boolean;
  choice?: string;
  settings?: { visionCapable: boolean; allowVideoClips: boolean };
};
export type Version = { id: number; title: string; savedMs: number };
export type Report = {
  handle: number;
  modelId?: string | null;
  focus?: string;
  discussion?: {
    spend?: Spend;
    label: string;
    target: Target;
    question: string;
    answer: string;
    modelId: string | null;
  }[];

  title: string;
  summary: string;
  lines: number;
  visual?: Sample[];
  imageLimit?: number;
  reused?: boolean;
  usage?: {
    spend?: Spend;
    requests: number;
    images: number;
    resumed: number;
    resumedImages?: number;
    resumedSummaries?: number;
  } | null;
  keyframesOnly?: boolean;
  sections: {
    title: string;
    summary: string;
    startMs: number;
    endMs: number;
    points: Point[];
  }[];
};
type Progress = {
  stage: "read" | "combine" | "visual" | "scan" | "digest" | "inspect";
  current: number;
  total: number;
};
type Source =
  | { mode: "online"; language: string; fallback: SubtitleQuery }
  | { mode: "selected"; choice: string };
type ImportResult =
  | { kind: "candidates"; items: SubtitleCandidate[] }
  | { kind: "saved"; choice: string; lines: number; added: boolean };
export const importTrack = (mediaPath: string, source: Source) =>
  invoke<ImportResult>("research_import", { mediaPath, source });

export const clearParts = () => invoke<number>("research_clear_parts");
export const cancelReport = (requestId: string) =>
  invoke<void>("research_cancel", { requestId });

export function analyze(
  task: {
    requestId: string;
    mediaPath: string;
    choice: string;
    profiles: AgentProfilesHint;
    modelId: string | null;
    focus: string;
    expand: boolean;
    frames: number;
    cache: boolean;
    resume?: boolean;
    callLimit?: number;
    settings: { visionCapable: boolean; allowVideoClips: boolean };
  },
  receive: (p: Progress) => void,
) {
  const onProgress = new Channel<Progress>();
  onProgress.onmessage = receive;
  return invoke<Report>("research_report", { task, onProgress });
}

export const exportReport = (format: string, content: string) =>
  invoke<boolean>("research_export", { format, content });

type Context = {
  requestId: string;
  profiles: AgentProfilesHint;
  modelId: string | null;
  handle: number;
  mediaPath: string;
};
export const lookupReference = (
  task: Context & { topic: string; section: number; point: number },
) => invoke<Report>("research_reference", { task });
export const askReport = (task: Context & StudyQuestion) =>
  invoke<Report>("research_ask", { task });
export const saveReport = (mediaPath: string, handle: number) =>
  invoke<number>("research_save", { mediaPath, handle });
export const reportVersions = (mediaPath: string) =>
  invoke<Version[]>("research_versions", { mediaPath });
export const openReport = (mediaPath: string, id: number) =>
  invoke<Report>("research_open", { mediaPath, id });
export const closeReport = (handle: number) =>
  invoke<void>("research_close", { handle });
export const replayReport = (input: {
  mediaPath: string;
  choice: string;
  id: number;
  revision: number;
  citation: Citation;
}) => invoke<void>("research_replay", { input });
