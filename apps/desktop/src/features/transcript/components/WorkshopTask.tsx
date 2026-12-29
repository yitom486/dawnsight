import type { ReactNode } from "react";
import { ChevronDown, type LucideIcon } from "lucide-react";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@dawnsight/ui/collapsible";

type Props = {
  title: string;
  icon: LucideIcon;
  hint: string;
  children: ReactNode;
  feedback?: ReactNode;
};

/** The owner keeps the draft and job alive. Only the task's form collapses. */
export function WorkshopTask({ title, icon: Icon, hint, children, feedback }: Props) {
  return (
    <Collapsible className="min-w-0 border-t border-border">
      <CollapsibleTrigger
        aria-label={title}
        className="group flex w-full items-center gap-3 rounded-md py-3 text-left hover:text-primary focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
      >
        <Icon className="size-4 shrink-0 text-muted-foreground" aria-hidden />
        <span className="min-w-0 flex-1 @[24rem]/workshop:flex @[24rem]/workshop:items-baseline @[24rem]/workshop:gap-3">
          <span className="block shrink-0 text-sm font-medium">{title}</span>
          <span className="block truncate text-xs text-muted-foreground">{hint}</span>
        </span>
        <ChevronDown className="size-4 shrink-0 text-muted-foreground group-aria-expanded:rotate-180" aria-hidden />
      </CollapsibleTrigger>
      <CollapsibleContent className="flex min-w-0 flex-col gap-3 pb-4 text-xs">
        {children}
      </CollapsibleContent>
      {feedback && <div className="space-y-2 text-xs wrap-anywhere pb-3 empty:hidden">{feedback}</div>}
    </Collapsible>
  );
}
