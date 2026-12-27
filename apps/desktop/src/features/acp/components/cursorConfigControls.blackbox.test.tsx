import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  act,
  cleanup,
  fireEvent,
  render,
  renderHook,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import type { SessionConfigOption } from "@dawnsight/chat-ui/types";

import { AssistantComposer } from "@dawnsight/chat-ui/components/chat/Composer";
import { ComposerModelControls } from "./ComposerModelControls";
import { useCursorConfigControls } from "../useCursorConfigControls";
import type { AcpStatus } from "../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: ((event: unknown) => void) | null = null;
  },
}));

import { invoke } from "@tauri-apps/api/core";

function selectOption(
  id: string,
  values: string[],
  extra: Partial<SessionConfigOption> = {},
): SessionConfigOption {
  return {
    id,
    name: id,
    description: null,
    category: null,
    ...extra,
    kind: {
      kind: "select",
      options: values.map((value) => ({ value, name: value, description: null })),
      current: values[0] ?? null,
    },
  };
}

const CURSOR_EXTRA: SessionConfigOption[] = [
  selectOption("session-mode", ["agent", "plan"], { category: "mode" }),
  selectOption("model", ["grok-4.7", "claude-sonnet-4"]),
  selectOption("reasoning-effort", ["low", "high"]),
  selectOption("context", ["256k", "500k"], { category: "context" }),
  {
    id: "fast",
    name: "fast",
    description: null,
    category: null,
    kind: { kind: "boolean", current: true },
  },
];

function cursorStatus(): AcpStatus {
  return {
    available: true,
    adapterFound: true,
    codexFound: false,
    activeProfileId: "cursor",
    profiles: [],
    message: "ok",
    hint: "",
    responsesOnlyNote: "",
    sessionActive: true,
    busy: false,
    sessionModelOptions: {
      models: [],
      reasoningEfforts: [],
      currentModelId: null,
      currentReasoningEffort: null,
      extraOptions: CURSOR_EXTRA,
    },
  };
}

function renderBar(status: AcpStatus | undefined) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={client}>
      <AssistantComposer
        value=""
        onChange={() => {}}
        onSend={() => {}}
        controls={<ComposerModelControls status={status} sessionConnected />}
      />
    </QueryClientProvider>,
  );
}

function renderCursorHook(status: AcpStatus | undefined) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return renderHook(
    () =>
      useCursorConfigControls({ status, sessionConnected: true }),
    {
      wrapper: ({ children }: { children: React.ReactNode }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      ),
    },
  );
}

beforeEach(() => {
  localStorage.clear();
  useAcpProfilesStore.setState({ activeProfileId: "cursor" });
  vi.mocked(invoke).mockImplementation(() => Promise.resolve(null));
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  localStorage.clear();
});

describe("cursor composer controls blackbox", () => {
  it("renders the five parameterized dimensions instead of the classic dropdowns", () => {
    renderBar(cursorStatus());

    expect(screen.getByLabelText("模式")).toBeInTheDocument();
    expect(screen.getByLabelText("模型")).toBeInTheDocument();
    expect(screen.getByLabelText("思考")).toBeInTheDocument();
    expect(screen.getByLabelText("上下文")).toBeInTheDocument();
    expect(screen.getByText("Fast")).toBeInTheDocument();
    // 经典模型/思考下拉此时是死的，一律隐藏。
    expect(screen.queryByLabelText("思考程度")).not.toBeInTheDocument();
    expect(screen.queryByLabelText("模型 ID")).not.toBeInTheDocument();
  });

  it("falls back to classic controls when cursor advertises no dimensions", () => {
    const status = cursorStatus();
    status.sessionModelOptions = {
      models: [],
      reasoningEfforts: [],
      currentModelId: null,
      currentReasoningEffort: null,
      extraOptions: [],
    };
    renderBar(status);

    expect(screen.queryByLabelText("模式")).not.toBeInTheDocument();
    expect(screen.getByLabelText("模型 ID")).toBeInTheDocument();
  });

  it("sends only advertised values through session/set_config_option", async () => {
    renderBar(cursorStatus());

    fireEvent.change(screen.getByLabelText("模型"), {
      target: { value: "claude-sonnet-4" },
    });
    await waitFor(() => {
      expect(vi.mocked(invoke)).toHaveBeenCalledWith(
        "acp_set_session_config",
        expect.objectContaining({
          configId: "model",
          value: "claude-sonnet-4",
        }),
      );
    });

    fireEvent.click(screen.getAllByLabelText("Fast")[0]!);
    await waitFor(() => {
      expect(vi.mocked(invoke)).toHaveBeenCalledWith(
        "acp_set_session_config",
        expect.objectContaining({ configId: "fast", value: "false" }),
      );
    });
  });

  it("refuses to send unlisted values instead of risking Invalid params", async () => {
    const { result } = renderCursorHook(cursorStatus());

    await act(async () => {
      await result.current.applyConfigOption("model", "grok-4.7[fast=false]");
    });

    expect(
      vi
        .mocked(invoke)
        .mock.calls.filter(([cmd]) => cmd === "acp_set_session_config"),
    ).toHaveLength(0);
    expect(result.current.controlError).toMatch("不在 Agent 下发列表中");
  });

  it("ignores other agents entirely", () => {
    useAcpProfilesStore.setState({ activeProfileId: "codex" });
    renderBar(cursorStatus());

    expect(screen.queryByLabelText("模式")).not.toBeInTheDocument();
    expect(screen.queryByText("Fast")).not.toBeInTheDocument();
  });

  it("applies optimistically and drains queued switches in order", async () => {
    const pending: ((value: unknown) => void)[] = [];
    vi.mocked(invoke).mockImplementation((cmd: string) => {
      if (cmd === "acp_set_session_config") {
        return new Promise((resolve) => {
          pending.push(resolve);
        });
      }
      return Promise.resolve(null);
    });
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    const setQueriesDataSpy = vi.spyOn(client, "setQueriesData");
    const { result } = renderHook(
      () => useCursorConfigControls({ status: cursorStatus(), sessionConnected: true }),
      {
        wrapper: ({ children }: { children: React.ReactNode }) => (
          <QueryClientProvider client={client}>{children}</QueryClientProvider>
        ),
      },
    );

    // 连点两次：都不丢，第二次进队列；UI 没等服务端就已落定。
    act(() => {
      result.current.applyConfigOption("model", "grok-4.7");
      result.current.applyConfigOption("model", "claude-sonnet-4");
    });
    expect(result.current.applying).toBe(true);
    expect(setQueriesDataSpy).toHaveBeenCalledTimes(2);
    const latestUpdater = setQueriesDataSpy.mock.calls[1][1] as (
      old: unknown,
    ) => {
      sessionModelOptions: {
        extraOptions: { id: string; kind: { current?: string } }[];
      };
    };
    const otherAgent = { ...cursorStatus(), activeProfileId: "codex" };
    expect(latestUpdater(otherAgent)).toBe(otherAgent);
    const merged = latestUpdater({
      activeProfileId: "cursor",
      sessionModelOptions: {
        models: [],
        reasoningEfforts: [],
        extraOptions: CURSOR_EXTRA,
      },
    });
    expect(
      merged.sessionModelOptions.extraOptions.find((o) => o.id === "model")?.kind,
    ).toMatchObject({ current: "claude-sonnet-4" });

    await act(async () => {
      pending[0]?.({
        models: [],
        reasoningEfforts: [],
        extraOptions: CURSOR_EXTRA,
      });
    });
    // 第一个落定，第二个接上，仍在下发中。
    expect(result.current.applying).toBe(true);
    await act(async () => {
      pending[1]?.({
        models: [],
        reasoningEfforts: [],
        extraOptions: CURSOR_EXTRA,
      });
    });

    const sets = vi
      .mocked(invoke)
      .mock.calls.filter(([cmd]) => cmd === "acp_set_session_config");
    expect(sets).toHaveLength(2);
    expect(sets[0]?.[1]).toMatchObject({ profileId: "cursor", configId: "model", value: "grok-4.7" });
    expect(sets[1]?.[1]).toMatchObject({
      configId: "model",
      value: "claude-sonnet-4",
    });
    expect(result.current.applying).toBe(false);
    expect(result.current.controlError).toBeNull();
  });

  it("renders bracket-variant suffix thinking and Fast controls and sends only exact listed variant IDs", async () => {
    const status = cursorStatus();
    status.sessionModelOptions = {
      models: [],
      reasoningEfforts: [],
      currentModelId: null,
      currentReasoningEffort: null,
      extraOptions: [
        {
          id: "model",
          name: "模型",
          description: null,
          category: "model",
          kind: {
            kind: "select",
            current: "grok-4.7[reasoning_effort=high,fast=false]",
            options: [
              {
                value: "grok-4.7[reasoning_effort=high,fast=false]",
                name: "grok-4.7[reasoning_effort=high,fast=false]",
                description: null,
              },
              {
                value: "grok-4.7[reasoning_effort=medium,fast=false]",
                name: "grok-4.7[reasoning_effort=medium,fast=false]",
                description: null,
              },
              {
                value: "grok-4.7[reasoning_effort=high,fast=true]",
                name: "grok-4.7[reasoning_effort=high,fast=true]",
                description: null,
              },
            ],
          },
        },
      ],
    };

    renderBar(status);

    const thinkingSelect = screen.getByRole("combobox", { name: "思考" });
    expect(thinkingSelect).toHaveValue("high");
    const fastCheckbox = screen.getByRole("checkbox", { name: /Fast/ });
    expect(fastCheckbox).not.toBeChecked();

    fireEvent.click(fastCheckbox);
    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith(
        "acp_set_session_config",
        expect.objectContaining({
          configId: "model",
          value: "grok-4.7[reasoning_effort=high,fast=true]",
        }),
      );
    });

    fireEvent.change(thinkingSelect, { target: { value: "medium" } });
    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith(
        "acp_set_session_config",
        expect.objectContaining({
          configId: "model",
          value: "grok-4.7[reasoning_effort=medium,fast=false]",
        }),
      );
    });
  });
});
