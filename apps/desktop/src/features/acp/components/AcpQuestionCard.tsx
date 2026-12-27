import { useId, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";

import { errorMessage } from "@/lib/format";
import type { AcpElicitationEvent } from "../types";

export type AcpQuestion = Extract<AcpElicitationEvent, { type: "elicitationRequest" }>;
type Scalar = string | number | boolean;
type Answer = Scalar | string[];
type Choice = { value: string; label: string };
type Field = { key: string; label: string; required: boolean; type: string; options?: Choice[]; min?: number; max?: number };

function record(value: unknown): Record<string, unknown> | undefined {
  return value && typeof value === "object" && !Array.isArray(value)
    ? value as Record<string, unknown>
    : undefined;
}

function textOptions(value: unknown): string[] | undefined {
  if (!Array.isArray(value) || !value.every((item) => typeof item === "string")) return undefined;
  return value.slice(0, 100) as string[];
}

function choicesOf(values: unknown, titled: unknown): Choice[] | undefined {
  const plain = textOptions(values);
  if (plain) return plain.map((value) => ({ value, label: value }));
  if (!Array.isArray(titled) || titled.length > 100) return undefined;
  const options: Choice[] = [];
  for (const item of titled) {
    const choice = record(item);
    if (typeof choice?.const !== "string") return undefined;
    options.push({ value: choice.const, label: typeof choice.title === "string" ? choice.title : choice.const });
  }
  return options;
}

function finite(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined;
}

function fieldsOf(schema: unknown): Field[] | null {
  const object = record(schema);
  if (!object) return null;
  const properties = record(object.properties ?? {});
  if (!properties || Object.keys(properties).length > 24) return null;
  const required = new Set(textOptions(object.required));
  if ([...required].some((key) => !Object.prototype.hasOwnProperty.call(properties, key))) return null;
  const fields: Field[] = [];
  for (const [key, descriptor] of Object.entries(properties)) {
    const data = record(descriptor);
    const type = data?.type;
    const items = record(data?.items);
    const options = choicesOf(data?.enum ?? items?.enum, data?.oneOf ?? items?.anyOf);
    if (typeof type !== "string" || !["string", "number", "integer", "boolean", "array"].includes(type)
      || (type === "array" && !options?.length)
      || ((data?.enum != null || data?.oneOf != null) && !options)) {
      if (required.has(key)) return null;
      continue;
    }
    const min = finite(type === "string" ? data?.minLength : type === "array" ? data?.minItems : data?.minimum);
    const max = finite(type === "string" ? data?.maxLength : type === "array" ? data?.maxItems : data?.maximum);
    fields.push({ key, type, required: required.has(key), options, min, max, label: String(data?.title ?? key).slice(0, 120) });
  }
  return fields;
}

function safeUrl(raw: string | undefined): URL | null {
  if (!raw) return null;
  try {
    const url = new URL(raw);
    return url.protocol === "https:" && !url.username && !url.password ? url : null;
  } catch {
    return null;
  }
}

export function AcpQuestionCard({ question, onDone, profileId }: { profileId: string; question: AcpQuestion; onDone: (id: string) => void }) {
  const titleId = useId();
  const [values, setValues] = useState<Record<string, Answer>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const answering = useRef(false);
  const fields = question.mode === "form" ? fieldsOf(question.schema) : null;
  const url = question.mode === "url" ? safeUrl(question.url) : null;
  const supported = question.mode === "form" ? fields !== null : url !== null;
  const inputClass = "rounded border border-input bg-background px-2 py-1 text-sm";
  const buttonClass = "rounded border border-input px-2 py-1 disabled:opacity-50";
  const setValue = (key: string, value: Answer) => setValues((current) => ({ ...current, [key]: value }));
  const respond = async (action: "accept" | "decline" | "cancel") => {
    if (answering.current) return;
    const content: Array<[string, Answer]> = [];
    if (action === "accept") {
      if (!supported) return;
      for (const field of fields ?? []) {
        const raw = Object.prototype.hasOwnProperty.call(values, field.key) ? values[field.key] : undefined;
        if (raw === undefined || (typeof raw === "string" && !raw.trim()) || (Array.isArray(raw) && raw.length === 0)) {
          if (!field.required) continue;
          setError(`请填写「${field.label}」`);
          return;
        }
        const value = field.type === "integer" || field.type === "number" ? Number(raw) : raw;
        if (typeof value === "number" && (!Number.isFinite(value) || (field.type === "integer" && !Number.isSafeInteger(value)))) {
          setError(`「${field.label}」的数字格式不正确`);
          return;
        }
        const measured = typeof value === "number" ? value : typeof value === "string" ? [...value].length
          : Array.isArray(value) ? value.length : undefined;
        if (measured !== undefined && ((field.min !== undefined && measured < field.min) ||
          (field.max !== undefined && measured > field.max))) {
          setError(`「${field.label}」超出允许范围`);
          return;
        }
        content.push([field.key, value]);
      }
    }
    answering.current = true;
    setBusy(true);
    setError(null);
    try {
      await invoke("acp_respond_elicitation", {
        profileId,
        requestId: question.requestId,
        response: action === "accept" && question.mode === "form"
          ? { action, content: Object.fromEntries(content) }
          : { action },
      });
      onDone(question.requestId);
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      answering.current = false;
      setBusy(false);
    }
  };
  return (
    <section aria-labelledby={titleId} className="space-y-2 rounded-md border border-border p-3 text-xs">
      <p id={titleId} className="font-medium">Agent 需要你回答</p>
      <p className="whitespace-pre-wrap break-words">{question.message}</p>
      {url ? (
        <div className="space-y-1">
          <p>将通过系统浏览器打开：<span className="break-all">{url.origin}</span></p>
          <button type="button" className={buttonClass} disabled={busy} onClick={() => {
            void openUrl(url.href).catch((err) => setError(errorMessage(err)));
          }}>打开链接</button>
        </div>
      ) : null}
      {!supported ? <p>当前不支持此提问格式，可以拒绝或取消。</p> : null}
      <form className="space-y-2" onSubmit={(event) => { event.preventDefault(); void respond("accept"); }}>
        {fields?.map((field) => {
          const value = Object.prototype.hasOwnProperty.call(values, field.key) ? values[field.key] : undefined;
          return field.type === "array" ? (
            <label key={field.key} className="flex flex-col gap-1">
              {field.label}{field.required ? " *" : ""}
              <select multiple className={inputClass} value={Array.isArray(value) ? value : []} disabled={busy}
                onChange={(event) => setValue(field.key, Array.from(event.target.selectedOptions, (option) => option.value))}>
                {field.options?.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
              </select>
            </label>
          ) : (
            <label key={field.key} className="flex flex-col gap-1">
              {field.label}{field.required ? " *" : ""}
              {field.type === "boolean" || field.options ? (
                <select className={inputClass} value={String(value ?? "")} disabled={busy}
                  onChange={(event) => setValue(field.key, field.type === "boolean" && event.target.value
                    ? event.target.value === "true" : event.target.value)}>
                  <option value="">请选择</option>
                  {field.type === "boolean" ? <><option value="true">是</option><option value="false">否</option></>
                    : field.options?.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
                </select>
              ) : (
                <input className={inputClass} disabled={busy} value={String(value ?? "")} maxLength={2048}
                  inputMode={field.type === "number" || field.type === "integer" ? "decimal" : "text"}
                  onChange={(event) => setValue(field.key, event.target.value)} />
              )}
            </label>
          );
        })}
        <div className="flex gap-2">
          <button type="submit" className={buttonClass} disabled={busy || !supported}>{url ? "确认继续" : "提交回答"}</button>
          <button type="button" className={buttonClass} disabled={busy} onClick={() => { void respond("decline"); }}>拒绝</button>
          <button type="button" className={buttonClass} disabled={busy} onClick={() => { void respond("cancel"); }}>取消</button>
        </div>
      </form>
      {error ? <p role="alert" className="text-destructive">{error}</p> : null}
    </section>
  );
}
