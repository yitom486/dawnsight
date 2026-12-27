import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createDawnsightChatSession } from "@dawnsight/chat-ui/dawnsightSession";
import { PermissionPrompt } from "./PermissionPrompt";

const respond = vi.hoisted(() => vi.fn());
vi.mock("../api", () => ({ respondAcpPermission: respond }));
afterEach(() => {
  cleanup();
  respond.mockReset();
});

function request(requestId: string) {
  return {
    requestId,
    title: "核对原句",
    options: [
      { optionId: "allow-" + requestId, name: "本次允许", kind: "allow_once" },
      { optionId: "deny-" + requestId, name: "拒绝", kind: "reject_once" },
    ],
  };
}

describe("Montree approval queue", () => {
  it("routes same-title requests by ID, prevents duplicate responses and ignores stale receipts", async () => {
    const session = createDawnsightChatSession({ initialProfileId: "local" });
    for (const id of ["one", "two", "one"])
      session.requestPermission(request(id), "local");
    const view = () => (
      <PermissionPrompt
        profileId="local"
        queue={session.getPermissionQueue("local")}
        onDone={session.clearPermission}
      />
    );
    const { rerender } = render(view());
    fireEvent.click(screen.getByRole("button", { name: "下一条待审批请求" }));
    expect(screen.getByTestId("bui-approval-card").dataset.requestKey).toBe(
      "two",
    );
    let done = () => {};
    respond.mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          done = resolve;
        }),
    );
    const allow = screen.getByRole("button", { name: "本次允许" });
    fireEvent.click(allow);
    fireEvent.click(allow);
    expect(respond).toHaveBeenCalledTimes(1);
    expect(respond).toHaveBeenCalledWith("two", "allow-two", "local");
    expect(
      screen
        .getByRole("button", { name: "上一条待审批请求" })
        .hasAttribute("disabled"),
    ).toBe(true);
    done();
    await waitFor(() =>
      expect(session.getPermissionQueue("local")).toHaveLength(1),
    );
    session.clearPermission("two");
    rerender(view());
    expect(screen.getByTestId("bui-approval-card").dataset.requestKey).toBe(
      "one",
    );
    respond.mockResolvedValueOnce(undefined);
    fireEvent.click(screen.getByRole("button", { name: "拒绝" }));
    await waitFor(() => expect(session.getPendingPermission()).toBeNull());
    expect(respond).toHaveBeenLastCalledWith("one", "deny-one", "local");
  });

  it("promotes the next request and discards the queue on profile change and disconnect", () => {
    const session = createDawnsightChatSession({ initialProfileId: "local" });
    for (const id of ["one", "two", "three"])
      session.requestPermission(request(id), "local");
    session.clearPermission("one");
    expect(session.getPendingPermission()?.requestId).toBe("two");
    expect(session.getPermissionQueue("other")).toHaveLength(0);
    session.ensureProfile("other", true);
    session.requestPermission(request("late"), "local");
    expect(session.getPendingPermission()).toBeNull();
    session.requestPermission(request("four"), "other");
    session.requestPermission(request("five"), "other");
    session.setConnectionStatus("disconnected");
    expect(session.getPermissionQueue("other")).toHaveLength(0);
  });
});
