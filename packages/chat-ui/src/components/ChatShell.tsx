import { cn } from "@dawnsight/ui";

/** Unified max-width column for the whole chat surface. */
export function ChatShell({
  children,
  ...rest
}: {
  children: React.ReactNode;
} & React.HTMLAttributes<HTMLDivElement>) {
  return (
    <div className="flex min-h-0 flex-1 flex-col" {...rest}>
      <div className="mx-auto flex h-full min-h-0 w-full max-w-2xl flex-col overflow-y-auto px-4">
        {children}
      </div>
    </div>
  );
}

type ColumnProps = {
  children: React.ReactNode;
  className?: string;
};

/** Same content width for messages, activity feed, composer. */
export function ChatColumn({ children, className, ...rest }: ColumnProps & React.HTMLAttributes<HTMLDivElement>) {
  return (
    <div className={cn("w-full min-w-0", className)} {...rest}>
      {children}
    </div>
  );
}
