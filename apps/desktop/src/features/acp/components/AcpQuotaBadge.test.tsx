import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { AcpQuotaBadge } from "./AcpQuotaBadge";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));

function renderBadge(busy: boolean) {
  const client = new QueryClient({ defaultOptions: { queries: { gcTime: 0 } } });
  const badge = (nextBusy: boolean) => (
    <QueryClientProvider client={client}>
      <AcpQuotaBadge profileId="codex-native" sessionId="thread-1" busy={nextBusy} />
    </QueryClientProvider>
  );
  const result = render(badge(busy));
  return { rerender: (next: boolean) => result.rerender(badge(next)) };
}

afterEach(() => {
  cleanup();
  mocks.invoke.mockReset();
});

describe("AcpQuotaBadge", () => {
  it("does not probe until chat is idle, then renders ChatQuotaBadge details on hover and refreshes on click", async () => {
    mocks.invoke.mockResolvedValue({
      status: "warning",
      windows: [
        { label: "short", percentLeft: 50, windowDurationMins: 300 },
        { label: "周限额", group: "Gemini Models", percentLeft: 10, resetsAt: "18:05" },
      ],
    });
    const { rerender } = renderBadge(true);
    expect(mocks.invoke).not.toHaveBeenCalled();

    rerender(false);
    const badge = await screen.findByTestId("chat-quota-badge");
    expect(badge).toHaveTextContent("周 10%");
    expect(badge).toHaveAttribute("aria-label", "配额告警");
    expect(mocks.invoke).toHaveBeenCalledWith("acp_session_quota", {
      profileId: "codex-native",
      sessionId: "thread-1",
    });

    const user = userEvent.setup();
    await user.hover(badge);
    expect(await screen.findByTestId("chat-quota-popover")).toBeInTheDocument();
    expect(screen.getByText("5 小时额度")).toBeInTheDocument();
    expect(screen.getByText("周限额")).toBeInTheDocument();
    expect(screen.getByText("剩余 10%")).toBeInTheDocument();
    expect(screen.getByText("重置时间：18:05")).toBeInTheDocument();

    await user.click(badge);
    await waitFor(() => {
      expect(mocks.invoke).toHaveBeenCalledTimes(2);
    });
  });

  it("stays quiet when the SDK has no quota information or the provider errors", async () => {
    for (const outcome of [null, new Error("provider details")]) {
      if (outcome instanceof Error) mocks.invoke.mockRejectedValueOnce(outcome);
      else mocks.invoke.mockResolvedValueOnce(outcome);
      renderBadge(false);
      await waitFor(() => expect(mocks.invoke).toHaveBeenCalled());
      expect(screen.queryByTestId("chat-quota-badge")).not.toBeInTheDocument();
      expect(screen.queryByText("provider details")).not.toBeInTheDocument();
      cleanup();
      mocks.invoke.mockClear();
    }
  });
});
