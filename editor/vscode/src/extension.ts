import * as fs from "fs";
import * as path from "path";
import { commands, ExtensionContext, window, workspace, WorkspaceConfiguration } from "vscode";
import { LanguageClient, ServerOptions } from "vscode-languageclient/node";

let client: LanguageClient | undefined;

/** The command running the server: the one of the settings, else the binary of the extension, else specls. */
function server(context: ExtensionContext): ServerOptions {
  const config = workspace.getConfiguration("specls");
  const bundled = context.asAbsolutePath(path.join("server", process.platform === "win32" ? "specls.exe" : "specls"));
  const command = config.get<string>("server.path") || (fs.existsSync(bundled) ? bundled : "specls");
  return { command, args: [...options(config), ...config.get<string[]>("server.args", [])] };
}

/** The options of the server that the settings give, before those of specls.server.args, which win. */
function options(config: WorkspaceConfiguration): string[] {
  const args = [];
  const linter = config.get<string>("linter");
  if (linter && linter !== "auto") {
    args.push("--linter", linter);
  }
  if (!config.get("shellcheck", true)) {
    args.push("--no-shellcheck");
  }
  if (!config.get("checks", true)) {
    args.push("--no-checks");
  }
  for (const code of config.get<string[]>("ignore", [])) {
    args.push("--ignore", code);
  }
  const altLinux = config.get<string>("altLinux");
  if (altLinux && altLinux !== "auto") {
    args.push("--alt-linux", altLinux);
  }
  const expand = config.get<string>("expand");
  if (expand === "on" || expand === "off") {
    args.push(expand === "on" ? "--expand" : "--no-expand");
  }
  if (!config.get("bumpRelease", true)) {
    args.push("--no-bump");
  }
  const image = config.get<string>("container");
  if (image) {
    args.push("--container", image);
  }
  return args;
}

/** Start the server, in a trusted workspace only: its settings give the command, and the linter runs its specs' code. */
async function start(context: ExtensionContext): Promise<void> {
  if (!workspace.isTrusted) {
    return;
  }
  const options = server(context);
  client = new LanguageClient("specls", "specls", options, {
    documentSelector: [
      { scheme: "file", language: "rpmspec" },
      { scheme: "file", language: "rpm-macros" },
    ],
  });
  try {
    await client.start();
  } catch (e) {
    const command = "command" in options ? options.command : "";
    window.showErrorMessage(`specls can't start ${command}: ${e}. See the setting specls.server.path.`);
  }
}

/** Stop the server, if it runs: one that failed to start throws when stopped. */
async function stop(): Promise<void> {
  await client?.stop().catch(() => undefined);
}

async function restart(context: ExtensionContext): Promise<void> {
  await stop();
  await start(context);
}

export async function activate(context: ExtensionContext): Promise<void> {
  context.subscriptions.push(
    commands.registerCommand("specls.restart", () => restart(context)),
    workspace.onDidChangeConfiguration((e) => {
      if (e.affectsConfiguration("specls")) {
        void restart(context);
      }
    }),
    workspace.onDidGrantWorkspaceTrust(() => restart(context)),
  );
  await start(context);
}

export function deactivate(): Promise<void> {
  return stop();
}
