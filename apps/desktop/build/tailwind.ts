import { readFile } from "node:fs/promises";
import path from "node:path";
import { Scanner } from "@tailwindcss/oxide";
import { compile } from "tailwindcss";
import { createIdResolver, normalizePath, type Plugin } from "vite";

// Compile only the application's Tailwind entry. Vite continues to process
// ordinary stylesheets and handles CSS targets, bundling and minification.
export function desktopTailwind(): Plugin {
  let entry: string;
  let resolve: ReturnType<typeof createIdResolver>;
  let watchRoots: string[] = [];

  return {
    name: "dawnsight:tailwind",
    enforce: "pre",
    configResolved(config) {
      entry = normalizePath(path.resolve(config.root, "src/index.css"));
      resolve = createIdResolver(config, {
        conditions: ["style", "development|production"],
        mainFields: ["style", "main"],
        extensions: [".css"],
        preferRelative: true,
        tryIndex: false,
      });
    },
    async transform(code, id) {
      if (id !== entry && id !== entry + "?direct") return;
      const root = this.environment.config.root;
      const compiler = await compile(code, {
        from: entry,
        base: path.dirname(entry),
        loadStylesheet: async (request, base) => {
          const file = await resolve(this.environment, request, path.join(base, "index.css"));
          if (!file || !file.endsWith(".css")) {
            this.error(`Cannot resolve CSS import ${request} from ${base}`);
          }
          this.addWatchFile(file);
          return { path: file, base: path.dirname(file), content: await readFile(file, "utf8") };
        },
      });

      // Respect @source paths relative to the stylesheet that declared them,
      // including shared workspace components and the installed chat library.
      const sources = [...compiler.sources];
      if (compiler.root === null) {
        // Avoid scanning native code, generated output and the entire Bun tree
        // when a source archive is built outside a Git checkout.
        sources.push(
          { base: root, pattern: "index.html", negated: false },
          { base: path.join(root, "src"), pattern: "**/*", negated: false },
        );
      } else if (compiler.root !== "none") {
        sources.push({ ...compiler.root, negated: false });
      }
      const scanner = new Scanner({ sources });
      const css = compiler.build(scanner.scan());
      if (this.environment.config.command === "serve") {
        const roots = scanner.globs.map(({ base }) => normalizePath(base) + "/");
        watchRoots = Array.from(new Set(roots.filter((dir) => !dir.includes("/node_modules/"))));
        // Watch workspace directories too, so new files outside Vite's root
        // can trigger a re-scan before any JavaScript module imports them.
        for (const dir of watchRoots) this.addWatchFile(dir);
      }
      for (const file of scanner.files) this.addWatchFile(file);
      return { code: css, map: null };
    },
    hotUpdate({ file, modules, timestamp }) {
      // A source module can change the set of utilities without importing CSS.
      if (!watchRoots.some((root) => normalizePath(file).startsWith(root))) return;
      const sheet = this.environment.moduleGraph.getModuleById(entry);
      if (sheet) {
        this.environment.moduleGraph.invalidateModule(sheet, new Set(), timestamp, true);
        if (!modules.includes(sheet)) return [...modules, sheet];
      }
    },
  };
}
