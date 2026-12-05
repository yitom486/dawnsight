import { useDeferredValue, useEffect, useState, type ComponentProps } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  ChatMarkdown as YitomChatMarkdown,
  type ChatMarkdownComponents,
  type ChatMarkdownControls,
  type ChatMarkdownTheme,
} from "@yitom/chat-ui";
import { defaultUrlTransform } from "streamdown";

import { enhanceCitationChildren } from "@/features/evidence/EvidenceLink";
import { cn } from "@dawnsight/ui/utils";

type Props = {
  content: string;
  className?: string;
  streaming?: boolean;
};

/**
 * Agent reply renderer — delegates streaming parsing, normalization, CJK/math/code
 * rendering, and table/code controls to `@yitom/chat-ui`'s `ChatMarkdown`, while
 * applying Dawnsight's security posture, HWND-safe controls, external opener, and
 * `[timestamp]` evidence citation links.
 */
const DAWNSIGHT_CONTROLS: ChatMarkdownControls = {
  table: { copy: true, download: false, fullscreen: false },
  code: { copy: true, download: false },
  mermaid: false,
  image: false,
};

const DUMMY_ELEMENT: Parameters<typeof defaultUrlTransform>[2] = {
  type: "element",
  tagName: "a",
  properties: {},
  children: [],
};

export function chatUrlTransform(url: string, key = "href"): string {
  const trimmed = url.trim();
  // Allow only web/mail links. Everything else (file:, javascript:, custom schemes,
  // anchors, relative paths) loses its URL cleanly.
  if (/^(https?:|mailto:)/i.test(trimmed)) {
    return defaultUrlTransform(trimmed, key, DUMMY_ELEMENT) ?? "";
  }
  return "";
}

const DawnsightLink: NonNullable<ChatMarkdownComponents["a"]> = ({
  href,
  children,
  ...props
}) => {
  const safeHref = chatUrlTransform(typeof href === "string" ? href : "", "href");
  return (
    <a
      {...(props as ComponentProps<"a">)}
      href={safeHref || undefined}
      target="_blank"
      rel="noreferrer noopener"
      className="font-medium text-info underline underline-offset-2 hover:opacity-80"
      onClick={(event) => {
        if (!safeHref) {
          event.preventDefault();
          return;
        }
        if (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window) {
          event.preventDefault();
          void openUrl(safeHref).catch(() => {});
        }
      }}
    >
      {children}
    </a>
  );
};

const DawnsightImage: NonNullable<ChatMarkdownComponents["img"]> = ({
  src,
  alt,
  ...props
}) => {
  const safeSrc = chatUrlTransform(typeof src === "string" ? src : "", "src");
  if (!safeSrc) return null;
  return (
    <img
      {...(props as ComponentProps<"img">)}
      src={safeSrc}
      alt={typeof alt === "string" ? alt : ""}
      loading="lazy"
    />
  );
};

const DAWNSIGHT_COMPONENTS: ChatMarkdownComponents = {
  a: DawnsightLink,
  img: DawnsightImage,
};

function resolveDocumentTheme(): ChatMarkdownTheme {
  if (typeof document === "undefined") return "dark";
  return document.documentElement.dataset.theme === "light" ? "light" : "dark";
}

function useDawnsightMarkdownTheme(): ChatMarkdownTheme {
  const [theme, setTheme] = useState<ChatMarkdownTheme>(resolveDocumentTheme);
  useEffect(() => {
    if (typeof document === "undefined" || typeof MutationObserver === "undefined") return;
    const root = document.documentElement;
    const sync = () => setTheme(resolveDocumentTheme());
    const observer = new MutationObserver(sync);
    observer.observe(root, { attributes: true, attributeFilter: ["data-theme", "class"] });
    return () => observer.disconnect();
  }, []);
  return theme;
}

export function ChatMarkdown({ content, className, streaming = false }: Props) {
  const deferredContent = useDeferredValue(content);
  const renderedContent = streaming ? deferredContent : content;
  const theme = useDawnsightMarkdownTheme();

  return (
    <div className={cn("chat-markdown", className)}>
      <YitomChatMarkdown
        text={renderedContent}
        streaming={streaming}
        theme={theme}
        urlTransform={chatUrlTransform}
        transformChildren={enhanceCitationChildren}
        components={DAWNSIGHT_COMPONENTS}
        controls={DAWNSIGHT_CONTROLS}
      />
    </div>
  );
}
