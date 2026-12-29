import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { errorMessage } from "@/lib/format";

export type VoiceMode = "local" | "audio";
export const RECORDING_LIMIT_MS = 60_000;

type Recording = {
  requestId: string;
  mode: VoiceMode;
  modelId: string | null;
  stopping: boolean;
};

type VoiceResult = {
  durationMs: number;
  audioBase64?: string;
  text?: string;
};

type VoiceState =
  | { phase: "idle"; error?: string }
  | { phase: "starting" | "processing" }
  | { phase: "recording"; startedAt: number }
  | { phase: "ready"; audioBase64: string; durationMs: number };

function release(requestId: string) {
  void invoke("voice_cancel", { requestId }).catch(() => {});
}

// The request outlives the mic while local transcription runs. Only its
// original, visible composer may accept the result. Raw audio stays ephemeral.
export function useVoiceInput(scopeKey: string, enabled: boolean, onText: (text: string) => void, onStarted?: () => void) {
  const [state, setState] = useState<VoiceState>({ phase: "idle" });
  const [elapsedMs, setElapsedMs] = useState(0);
  const current = useRef<Recording | null>(null);
  const appendText = useRef(onText);
  useLayoutEffect(() => {
    appendText.current = onText;
  }, [onText]);

  const cancel = useCallback(() => {
    const job = current.current;
    current.current = null;
    if (job) release(job.requestId);
    setState({ phase: "idle" });
  }, []);

  useLayoutEffect(() => {
    if (!enabled) return;
    const onVisibility = () => {
      if (document.hidden) cancel();
    };
    window.addEventListener("pagehide", cancel);
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      window.removeEventListener("pagehide", cancel);
      document.removeEventListener("visibilitychange", onVisibility);
      cancel();
    };
  }, [scopeKey, enabled, cancel]);

  async function start(mode: VoiceMode, modelId: string | null) {
    if (!enabled || current.current || state.phase !== "idle") return;
    const job = { requestId: crypto.randomUUID(), mode, modelId, stopping: false };
    current.current = job;
    setState({ phase: "starting" });
    setElapsedMs(0);
    try {
      await invoke("voice_start", { requestId: job.requestId });
      // An OS permission dialog can outlast cancellation or a profile change.
      if (current.current !== job) return release(job.requestId);
      onStarted?.();
      setState({ phase: "recording", startedAt: Date.now() });
    } catch (error) {
      if (current.current !== job) return;
      release(job.requestId);
      current.current = null;
      setState({ phase: "idle", error: errorMessage(error) });
    }
  }

  const stop = useCallback(async () => {
    const job = current.current;
    if (!job || job.stopping) return;
    job.stopping = true;
    setState({ phase: "processing" });
    const { requestId, mode, modelId } = job;
    try {
      const result = await invoke<VoiceResult>("voice_stop", { requestId, mode, modelId });
      if (current.current !== job) return;
      if (mode === "audio" && result.audioBase64) {
        setState({ phase: "ready", audioBase64: result.audioBase64, durationMs: result.durationMs });
      } else if (mode === "local" && result.text?.trim()) {
        appendText.current(result.text.trim());
        setState({ phase: "idle" });
      } else {
        setState({ phase: "idle", error: "没有收到有效语音，请重新录制" });
      }
    } catch (error) {
      if (current.current === job) {
        release(requestId);
        setState({ phase: "idle", error: errorMessage(error) });
      }
    } finally {
      if (current.current === job) current.current = null;
    }
  }, []);

  useEffect(() => {
    if (state.phase !== "recording") return;
    const timer = setInterval(() => {
      const elapsed = Date.now() - state.startedAt;
      setElapsedMs(Math.min(elapsed, RECORDING_LIMIT_MS));
      if (elapsed >= RECORDING_LIMIT_MS) void stop();
    }, 1000);
    return () => clearInterval(timer);
  }, [state, stop]);

  return { state, elapsedMs, start, stop, cancel };
}
