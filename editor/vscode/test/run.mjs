// Run test/suite.cjs in VS Code, on a workspace of one spec and of macro files, with the server of SPECLS, the debug build when unset, or
// the binary of the extension when empty. The VS Code of VSCODE_EXECUTABLE, or else a download of the latest; headless:
// Chromium's, or Xvfb's in CI.
import { runTests } from "@vscode/test-electron";
import * as fs from "fs";
import * as os from "os";
import * as path from "path";
import { fileURLToPath } from "url";

const root = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "specls-test-"));
const workspace = path.join(tmp, "workspace");
fs.mkdirSync(path.join(workspace, ".vscode"), { recursive: true });
const server = process.env.SPECLS ?? path.resolve(root, "../../target/debug/specls");
fs.writeFileSync(path.join(workspace, ".vscode/settings.json"), JSON.stringify(server ? { "specls.server.path": server } : {}));
fs.copyFileSync(path.join(root, "test/test.spec"), path.join(workspace, "test.spec"));
fs.mkdirSync(path.join(workspace, "rpm/macros.d"), { recursive: true });
for (const copy of ["rpm/macros.d/macros.test", ".rpmmacros"]) {
  fs.copyFileSync(path.join(root, "test/macros.test"), path.join(workspace, copy));
}
try {
  await runTests({
    vscodeExecutablePath: process.env.VSCODE_EXECUTABLE,
    extensionDevelopmentPath: root,
    extensionTestsPath: path.join(root, "test/suite.cjs"),
    launchArgs: [
      workspace,
      "--disable-extensions",
      "--disable-workspace-trust",
      "--user-data-dir", path.join(tmp, "user"),
      "--extensions-dir", path.join(tmp, "extensions"),
      ...(process.env.DISPLAY ? [] : ["--ozone-platform=headless"]),
    ],
  });
} finally {
  fs.rmSync(tmp, { recursive: true, force: true });
}
