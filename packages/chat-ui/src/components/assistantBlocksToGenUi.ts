import type { GenUiCardProps } from "@yitom/chat-ui/gen-ui";

import type {
  AgentTaskStatus,
  AgentTaskStatusBlock,
  AssistantAnchor,
  QuestionCardBlock,
  StructuredResultBlock,
  WatchFeedCardBlock,
} from "../assistantBlocks";

export type GenUiBlockResult = GenUiCardProps["result"];
export type BlockDensity = "default" | "compact";

const STATUS_LABELS: Record<AgentTaskStatus, string> = {
  queued: "排队中",
  running: "处理中",
  succeeded: "已完成",
  failed: "处理失败",
  cancelled: "已取消",
};

type BadgeTone = "primary" | "neutral" | "danger";

function statusTone(status: AgentTaskStatus): BadgeTone {
  switch (status) {
    case "running":
    case "succeeded":
      return "primary";
    case "failed":
      return "danger";
    case "queued":
    case "cancelled":
      return "neutral";
  }
}

export function formatBlockAnchor(
  anchor?: AssistantAnchor | null,
): string {
  if (!anchor) return "当前内容";
  if (typeof anchor.startMs === "number") return formatBlockTime(anchor.startMs);
  return `章节 ${anchor.chapterId}`;
}

export function formatBlockTime(milliseconds: number): string {
  if (!Number.isFinite(milliseconds) || milliseconds < 0) return "时间轴";
  const totalSeconds = Math.floor(milliseconds / 1000);
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  return `${minutes}:${seconds.toString().padStart(2, "0")}`;
}

/** 将后台任务状态块映射为 `@yitom/chat-ui/gen-ui` 纯 JSON 声明视图。 */
export function agentTaskBlockToGenUi(
  block: AgentTaskStatusBlock,
): GenUiBlockResult {
  const elements: GenUiBlockResult["spec"]["elements"] = {};
  const rootChildren: string[] = [];

  elements.statusBadge = {
    type: "Badge",
    props: {
      label: STATUS_LABELS[block.status],
      tone: statusTone(block.status),
    },
  };

  elements.header = {
    type: "DawnsightHeading",
    props: {
      level: 3,
      text: block.title,
      icon: block.status,
      layout: "row-between",
    },
    children: ["statusBadge"],
  };
  rootChildren.push("header");

  if (block.message) {
    elements.message = {
      type: "Text",
      props: {
        content: block.message,
        variant: "muted",
      },
    };
    rootChildren.push("message");
  }

  if (typeof block.progress === "number") {
    elements.progress = {
      type: "Progress",
      props: {
        label: "进度",
        value: block.progress,
        max: 100,
        showValue: true,
      },
    };
    rootChildren.push("progress");
  }

  elements.root = {
    type: "DawnsightSurface",
    props: {
      as: "section",
      blockKind: block.kind,
      taskId: block.taskId,
      ariaLabel: `任务状态：${block.title}`,
      surface: "muted",
      density: "default",
    },
    children: rootChildren,
  };

  return {
    schemaVersion: 1,
    kind: "gen-ui",
    id: block.id,
    title: block.title,
    spec: {
      root: "root",
      elements,
    },
  };
}

/** 将结构化回答块映射为 `@yitom/chat-ui/gen-ui` 纯 JSON 文档视图。 */
export function structuredResultBlockToGenUi(
  block: StructuredResultBlock,
  density: BlockDensity = "default",
): GenUiBlockResult {
  const compact = density === "compact";
  const elements: GenUiBlockResult["spec"]["elements"] = {};
  const rootChildren: string[] = [];
  const guardedChildren: string[] = [];

  elements.header = {
    type: "DawnsightHeading",
    props: {
      level: 3,
      text: block.title,
      ...(block.contract ? { subtitle: "结构化结果" } : {}),
      compact,
      variant: "document",
    },
  };
  rootChildren.push("header");

  if (block.metadata.length > 0) {
    elements.metadata = {
      type: "KeyValue",
      props: {
        columns: 2,
        items: block.metadata.map((item) => ({
          label: item.label,
          value: item.value,
        })),
      },
    };
    rootChildren.push("metadata");
  }

  if (block.summary) {
    elements.summary = {
      type: "DawnsightMarkdown",
      props: {
        content: block.summary,
        variant: "body",
      },
    };
    guardedChildren.push("summary");
  }

  block.sections.forEach((section, sectionIndex) => {
    const sectionKey = `sec-${sectionIndex}`;
    const sectionChildren: string[] = [];

    const headingKey = `${sectionKey}-title`;
    elements[headingKey] = {
      type: "DawnsightHeading",
      props: {
        level: 4,
        text: section.title,
        compact,
      },
    };
    sectionChildren.push(headingKey);

    section.paragraphs.forEach((paragraph, paragraphIndex) => {
      const pKey = `${sectionKey}-p-${paragraphIndex}`;
      elements[pKey] = {
        type: "DawnsightMarkdown",
        props: {
          content: paragraph,
          variant: "paragraph",
        },
      };
      sectionChildren.push(pKey);
    });

    if (section.items.length > 0) {
      const listKey = `${sectionKey}-items`;
      elements[listKey] = {
        type: "DawnsightMarkdown",
        props: {
          items: section.items,
          variant: "list",
        },
      };
      sectionChildren.push(listKey);
    }

    elements[sectionKey] = {
      type: "Stack",
      props: { gap: "sm" },
      children: sectionChildren,
    };
    guardedChildren.push(sectionKey);
  });

  if (block.actions.length > 0) {
    elements.actions = {
      type: "DawnsightActionRow",
      props: {},
    };
    guardedChildren.push("actions");
  }

  elements.spoilerGuard = {
    type: "DawnsightSpoilerGuard",
    props: { level: block.spoilerLevel },
    children: guardedChildren,
  };
  rootChildren.push("spoilerGuard");

  elements.root = {
    type: "DawnsightSurface",
    props: {
      as: "article",
      blockKind: block.kind,
      surface: "document",
      density,
    },
    children: rootChildren,
  };

  return {
    schemaVersion: 1,
    kind: "gen-ui",
    id: block.id,
    title: block.title,
    spec: {
      root: "root",
      elements,
    },
  };
}

/** 将观剧流卡片映射为 `@yitom/chat-ui/gen-ui` 纯 JSON 声明视图。 */
export function watchFeedCardBlockToGenUi(
  block: WatchFeedCardBlock,
  density: BlockDensity = "default",
): GenUiBlockResult {
  const compact = density === "compact";
  const elements: GenUiBlockResult["spec"]["elements"] = {};
  const rootChildren: string[] = [];
  const guardedChildren: string[] = [];

  elements.header = {
    type: "DawnsightHeading",
    props: {
      level: 3,
      text: block.title,
      ...(block.eyebrow ? { eyebrow: block.eyebrow } : {}),
      compact,
      variant: "card",
    },
  };
  rootChildren.push("header");

  if (block.summary) {
    elements.summary = {
      type: "DawnsightMarkdown",
      props: {
        content: block.summary,
        variant: compact ? "compact" : "body",
      },
    };
    guardedChildren.push("summary");
  }

  if (block.bullets.length > 0) {
    elements.bullets = {
      type: "DawnsightMarkdown",
      props: {
        items: block.bullets,
        variant: compact ? "compact-list" : "list",
      },
    };
    guardedChildren.push("bullets");
  }

  if (block.anchor) {
    elements.anchor = {
      type: "DawnsightMetaNote",
      props: {
        icon: "clock",
        text: `来源：${formatBlockAnchor(block.anchor)}`,
        compact,
      },
    };
    guardedChildren.push("anchor");
  }

  if (block.actions.length > 0) {
    elements.actions = {
      type: "DawnsightActionRow",
      props: {},
    };
    guardedChildren.push("actions");
  }

  elements.spoilerGuard = {
    type: "DawnsightSpoilerGuard",
    props: { level: block.spoilerLevel },
    children: guardedChildren,
  };
  rootChildren.push("spoilerGuard");

  if (block.spoilerLevel === "current") {
    elements.currentNote = {
      type: "DawnsightMetaNote",
      props: {
        icon: "bookmark",
        text: "内容基于当前观看位置",
        compact,
        subdued: true,
      },
    };
    rootChildren.push("currentNote");
  }

  elements.root = {
    type: "DawnsightSurface",
    props: {
      as: "article",
      blockKind: block.kind,
      surface: "card",
      density,
    },
    children: rootChildren,
  };

  return {
    schemaVersion: 1,
    kind: "gen-ui",
    id: block.id,
    title: block.title,
    spec: {
      root: "root",
      elements,
    },
  };
}

/** 将观众追问卡片映射为 `@yitom/chat-ui/gen-ui` 纯 JSON 声明视图。 */
export function questionCardBlockToGenUi(
  block: QuestionCardBlock,
  density: BlockDensity = "default",
): GenUiBlockResult {
  const compact = density === "compact";
  const headingId = `question-${block.id}`;
  const elements: GenUiBlockResult["spec"]["elements"] = {};
  const rootChildren: string[] = [];

  elements.header = {
    type: "DawnsightHeading",
    props: {
      level: 3,
      id: headingId,
      markdown: block.question,
      icon: "question",
      ...(block.anchor ? { subtitle: `来源：${formatBlockAnchor(block.anchor)}` } : {}),
      compact,
      variant: "question",
    },
  };
  rootChildren.push("header");

  if (block.options.length > 0) {
    elements.options = {
      type: "DawnsightActionRow",
      props: {
        compactSpacing: true,
      },
    };
    rootChildren.push("options");
  } else {
    elements.emptyHint = {
      type: "Text",
      props: {
        content: "可以在对话框中继续追问。",
        variant: "muted",
      },
    };
    rootChildren.push("emptyHint");
  }

  elements.root = {
    type: "DawnsightSurface",
    props: {
      as: "section",
      blockKind: block.kind,
      ariaLabelledBy: headingId,
      surface: "muted",
      density,
    },
    children: rootChildren,
  };

  return {
    schemaVersion: 1,
    kind: "gen-ui",
    id: block.id,
    title: block.question,
    spec: {
      root: "root",
      elements,
    },
  };
}
