import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { CompanionHeaderPanel } from "./CompanionHeaderPanel";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

function renderPanel() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={client}>
      <CompanionHeaderPanel onSelectTask={vi.fn()} renderHeader={(trigger) => (
        <header className="sticky top-0">{trigger}</header>
      )} />
      <div className="chat-scroll overflow-y-auto">
        <p>聊天流内容</p>
      </div>
    </QueryClientProvider>,
  );
}

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  vi.unstubAllGlobals();
  localStorage.clear();
});

describe("CompanionHeaderPanel", () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it("窄窗口首次打开优先保留输入区，尊重用户之后选择的展开状态", () => {
    vi.stubGlobal("innerWidth", 540);
    const first = renderPanel();
    fireEvent.click(screen.getByRole("button", { name: "展开观剧助手" }));
    first.unmount();
    renderPanel();
    expect(screen.getByRole("region", { name: "AI 观剧流" })).toBeInTheDocument();
  });

  it("宽窗口也默认收起，从工具栏展开观剧流与快捷操作", () => {
    const { container } = renderPanel();
    const trigger = screen.getByRole("button", { name: "展开观剧助手" });
    expect(trigger).toHaveAttribute("aria-expanded", "false");
    expect(container.querySelector("[data-companion-header]")).toBeNull();
    fireEvent.click(trigger);
    expect(
      screen.getByRole("button", { name: "收起观剧助手" }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("region", { name: "AI 观剧流" }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("group", { name: "快捷 AI 操作" }),
    ).toBeInTheDocument();
  });

  it("已存的展开偏好生效，收起再展开时同步持久化", () => {
    localStorage.setItem("dawnsight-companion-header-expanded-v2", "1");
    renderPanel();

    fireEvent.click(screen.getByRole("button", { name: "收起观剧助手" }));

    expect(
      screen.queryByRole("region", { name: "AI 观剧流" }),
    ).not.toBeInTheDocument();
    expect(screen.queryByRole("group", { name: "快捷 AI 操作" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "展开观剧助手" })).toBeInTheDocument();
    expect(localStorage.getItem("dawnsight-companion-header-expanded-v2")).toBe("0");

    fireEvent.click(screen.getByRole("button", { name: "展开观剧助手" }));
    expect(
      screen.getByRole("region", { name: "AI 观剧流" }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("group", { name: "快捷 AI 操作" }),
    ).toBeInTheDocument();
    expect(localStorage.getItem("dawnsight-companion-header-expanded-v2")).toBe("1");
  });

  it("文字和图标属于同一个开关", () => {
    renderPanel();

    fireEvent.click(screen.getByText("AI 观剧流"));
    expect(
      screen.getByRole("region", { name: "AI 观剧流" }),
    ).toBeInTheDocument();
    const trigger = screen.getByRole("button", { name: "收起观剧助手" });
    expect(trigger).toHaveAttribute("aria-expanded", "true");
    fireEvent.click(trigger);
    expect(screen.queryByRole("region", { name: "AI 观剧流" })).not.toBeInTheDocument();
  });

  it("面板在滚动流之外：聊天滚动区内没有观剧流与快捷操作", () => {
    const { container } = renderPanel();
    fireEvent.click(screen.getByRole("button", { name: "展开观剧助手" }));

    const scroller = container.querySelector(".chat-scroll");
    expect(scroller).toBeInTheDocument();
    expect(scroller?.textContent).toContain("聊天流内容");
    expect(scroller?.querySelector('[aria-label="AI 观剧流"]')).toBeNull();
    expect(scroller?.querySelector('[data-companion-header]')).toBeNull();

    const header = container.querySelector("[data-companion-header]");
    expect(header).toBeInTheDocument();
    expect(header?.querySelector('[aria-label="AI 观剧流"]')).toBeInTheDocument();
  });
});
