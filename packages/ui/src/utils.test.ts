import { describe, expect, it } from "vitest";

import { cn } from "./utils";

describe("cn", () => {
  it("merges class names and resolves tailwind conflicts", () => {
    expect(cn("px-2", "px-4")).toBe("px-4");
    const includeHidden = false;
    expect(cn("flex", includeHidden && "hidden", "flex-col")).toBe("flex flex-col");
  });
});
