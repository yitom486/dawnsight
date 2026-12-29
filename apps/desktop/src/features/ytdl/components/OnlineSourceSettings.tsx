import { useState } from "react";
import { ChevronDown } from "lucide-react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Channel } from "@tauri-apps/api/core";

import { Button } from "@dawnsight/ui/button";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@dawnsight/ui/collapsible";
import { errorMessage } from "@/lib/format";
import {
  getYtdlCookieStatus,
  getYtdlStatus,
  installYtdl,
  listBrowserProfiles,
  pickCookiesFile,
  setYtdlCookies,
  testYtdlCookies,
  type CookieBrowser,
  type CookieMode,
  type YtdlInstallEvent,
} from "@/features/ytdl";

const BROWSERS: { id: CookieBrowser; label: string }[] = [
  { id: "chrome", label: "Chrome" },
  { id: "edge", label: "Edge" },
  { id: "firefox", label: "Firefox" },
];

function recommendsCookieFile(message: string | undefined): boolean {
  if (!message) return false;
  return (
    message.includes("加密") ||
    message.includes("Cookie 文件") ||
    message.includes("任务管理器")
  );
}

export function OnlineSourceSettings({ loginRequired = false }: { loginRequired?: boolean }) {
  const [guideOpen, setGuideOpen] = useState<boolean>();
  const [browserOpen, setBrowserOpen] = useState<boolean>();
  const [actionError, setActionError] = useState<unknown>(null);
  const queryClient = useQueryClient();
  const statusQuery = useQuery({
    queryKey: ["ytdl-status"],
    queryFn: getYtdlStatus,
  });
  const cookieQuery = useQuery({
    queryKey: ["ytdl-cookies"],
    queryFn: getYtdlCookieStatus,
  });

  const cookie = cookieQuery.data;
  const selectedBrowser = cookie?.browser ?? "chrome";
  const browserMode = cookie?.mode === "browser";
  const fileMode = cookie?.mode === "file";

  const profilesQuery = useQuery({
    queryKey: ["ytdl-browser-profiles", selectedBrowser],
    queryFn: () => listBrowserProfiles(selectedBrowser),
    enabled: browserMode,
  });

  const testCookies = useMutation({
    mutationFn: testYtdlCookies,
  });

  const saveCookies = useMutation({
    mutationFn: setYtdlCookies,
    onSuccess: (status) => {
      testCookies.reset();
      queryClient.setQueryData(["ytdl-cookies"], status);
    },
  });

  const install = useMutation({
    mutationFn: async () => {
      const channel = new Channel<YtdlInstallEvent>();
      return installYtdl(channel);
    },
    onSuccess: (status) => {
      queryClient.setQueryData(["ytdl-status"], status);
    },
  });

  const ytdl = statusQuery.data;
  const busy =
    saveCookies.isPending || install.isPending || testCookies.isPending;

  // Report the latest action, including errors before a mutation starts (file picker).
  const runAction = async (action: () => Promise<unknown>) => {
    setActionError(null);
    try {
      await action();
    } catch (error) {
      setActionError(error);
    }
  };

  const persist = (input: {
    mode: CookieMode;
    browser?: CookieBrowser;
    browserProfile?: string | null;
    filePath?: string | null;
  }) =>
    saveCookies.mutateAsync({
      mode: input.mode,
      browser: input.browser ?? cookie?.browser ?? "chrome",
      browserProfile:
        input.browserProfile === undefined
          ? (cookie?.browserProfile ?? null)
          : input.browserProfile,
      filePath:
        input.filePath === undefined ? (cookie?.filePath ?? null) : input.filePath,
    });

  const setMode = (mode: CookieMode) => {
    void runAction(() =>
      persist({
        mode,
        filePath: mode === "file" ? cookie?.filePath ?? null : null,
        browserProfile: mode === "browser" ? cookie?.browserProfile ?? null : null,
      }),
    );
  };

  const setBrowser = (browser: CookieBrowser) => {
    void runAction(async () => {
      await persist({
        mode: "browser",
        browser,
        browserProfile: null,
        filePath: null,
      });
      await queryClient.invalidateQueries({
        queryKey: ["ytdl-browser-profiles", browser],
      });
    });
  };

  const setProfile = (browserProfile: string) => {
    void runAction(() =>
      persist({
        mode: "browser",
        browser: selectedBrowser,
        browserProfile,
        filePath: null,
      }),
    );
  };

  const importFile = async () => {
    const path = await pickCookiesFile();
    if (!path) return;
    await persist({
      mode: "file",
      browserProfile: null,
      filePath: path,
    });
    await testCookies.mutateAsync();
  };

  const profiles = profilesQuery.data ?? [];
  const profilesUnavailable = profilesQuery.isError && profiles.length === 0;
  const recommendFile =
    testCookies.data?.ok === false && recommendsCookieFile(testCookies.data.message);

  return (
    <section className="space-y-3 border-t border-border pt-5 text-xs wrap-anywhere">
      <h3 className="text-sm font-medium">在线解析 / 登录态</h3>
      <div className="flex flex-wrap items-center justify-between gap-2">
        {statusQuery.isError && !ytdl ? (
          <p role="alert" className="text-destructive">{errorMessage(statusQuery.error)}</p>
        ) : (
          <p className="text-muted-foreground">{ytdl?.message ?? "正在检查解析组件…"}</p>
        )}
        {ytdl?.installSupported && (
          <Button
            type="button"
            size="sm"
            variant="outline"
            disabled={busy}
            onClick={() => void runAction(() => install.mutateAsync())}
          >
            {install.isPending
              ? ytdl.cliReady ? "正在更新…" : "正在安装…"
              : ytdl.cliReady ? "更新在线解析组件" : "安装在线解析组件"}
          </Button>
        )}
      </div>
      <div className="space-y-1 leading-relaxed">
        {cookieQuery.isError && !cookie ? (
          <p role="alert" className="text-destructive">{errorMessage(cookieQuery.error)}</p>
        ) : (
          <p>{cookie?.message ?? "正在检查登录态…"}</p>
        )}
        <p className="text-muted-foreground">导入的登录态保存在本机，仅用于解析和播放，不会发送给 AI。</p>
      </div>

      <Collapsible open={guideOpen ?? (loginRequired || recommendFile)} onOpenChange={setGuideOpen}>
        <div className="flex flex-wrap items-center gap-2">
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={busy}
            onClick={() => void runAction(importFile)}
          >
            {fileMode ? "重新导入 cookies.txt" : "导入 cookies.txt"}
          </Button>
          {(fileMode || browserMode) && (
            <Button
              type="button"
              size="sm"
              variant="outline"
              disabled={busy || !ytdl?.cliReady}
              onClick={() => void runAction(() => testCookies.mutateAsync())}
            >
              {testCookies.isPending ? "测试中…" : "测试登录态是否可读"}
            </Button>
          )}
          <CollapsibleTrigger
            render={<Button type="button" variant="ghost" size="sm" />}
            className="gap-1 px-2 text-xs text-muted-foreground aria-expanded:[&>svg]:rotate-180"
          >
            导入步骤
            <ChevronDown aria-hidden="true" />
          </CollapsibleTrigger>
        </div>
        <CollapsibleContent>
          <ol className="mt-2 list-decimal space-y-1 pl-4 leading-relaxed text-muted-foreground">
            <li>在浏览器中登录视频网站，确认能播放该视频。</li>
            <li>仅导出该站点的 Netscape 格式 cookies.txt，文件不要超过 4 MiB。</li>
            <li>点「导入 cookies.txt」，等可读性测试通过后重新打开链接。</li>
          </ol>
        </CollapsibleContent>
      </Collapsible>

      {testCookies.data && (
        <p role={testCookies.data.ok ? "status" : "alert"}
          className={testCookies.data.ok ? "text-foreground" : "text-destructive"}>
          {testCookies.data.message}
        </p>
      )}
      {recommendFile && <p>浏览器直读失败时，请按上方三步导入 cookies.txt。</p>}
      {actionError != null && (
        <p role="alert" className="text-destructive">{errorMessage(actionError)}</p>
      )}
      {browserMode && profilesUnavailable && (
        <p role="alert" className="text-destructive">{errorMessage(profilesQuery.error)}</p>
      )}

      <Collapsible open={browserOpen ?? browserMode} onOpenChange={setBrowserOpen}>
        <CollapsibleTrigger
          render={<Button type="button" variant="ghost" size="sm" />}
          className="-ml-2 gap-1 px-2 text-xs text-muted-foreground aria-expanded:[&>svg]:rotate-180"
        >
          从浏览器读取或停用登录态
          <ChevronDown aria-hidden="true" />
        </CollapsibleTrigger>
        <CollapsibleContent className="space-y-2 pt-1">
          <p className="text-muted-foreground">
            浏览器登录态仅供解析使用。若播放也需要登录，请导入 cookies.txt。
          </p>
          <div className="flex flex-wrap gap-1.5">
            <Button
              type="button"
              size="sm"
              variant={cookie?.mode === "none" ? "default" : "outline"}
              aria-pressed={cookie?.mode === "none"}
              disabled={busy}
              onClick={() => setMode("none")}
            >
              不使用
            </Button>
            {BROWSERS.map((b) => (
              <Button
                key={b.id}
                type="button"
                size="sm"
                variant={
                  cookie?.mode === "browser" && cookie.browser === b.id
                    ? "default"
                    : "outline"
                }
                aria-pressed={cookie?.mode === "browser" && cookie.browser === b.id}
                disabled={busy}
                onClick={() => setBrowser(b.id)}
              >
                {b.label}
              </Button>
            ))}
          </div>

          {browserMode && !profilesUnavailable && (
            <div className="space-y-1.5">
              <p className="text-[11px] text-muted-foreground">选择配置档案</p>
              {profilesQuery.isLoading ? (
                <p className="text-muted-foreground">正在扫描本机配置档案…</p>
              ) : profiles.length === 0 ? (
                <p className="text-muted-foreground">
                  未找到可用配置档案，请改用上方导入 cookies.txt。
                </p>
              ) : (
                <div className="flex flex-wrap gap-1.5">
                  {profiles.map((profile) => (
                    <Button
                      key={profile.id}
                      className="h-auto min-h-9 min-w-0 max-w-full py-1 text-left whitespace-normal wrap-anywhere"
                      type="button"
                      size="sm"
                      variant={
                        cookie?.browserProfile === profile.id
                          ? "default"
                          : "outline"
                      }
                      aria-pressed={cookie?.browserProfile === profile.id}
                      disabled={busy}
                      onClick={() => setProfile(profile.id)}
                    >
                      {profile.label}
                    </Button>
                  ))}
                </div>
              )}
            </div>
          )}
        </CollapsibleContent>
      </Collapsible>
    </section>
  );
}
