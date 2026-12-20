// The extension in VS Code: the colors of its grammar, then those of the server, and its completion.
const assert = require("assert");
const vscode = require("vscode");

/** The first truthy result of `f`, tried again until the server answers. */
async function until(f) {
  for (let i = 0; i < 200; i++) {
    const result = await f();
    if (result) {
      return result;
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(`no result of ${f}`);
}

/** The semantic tokens of `uri`, as their line, column, length and type. */
async function semanticTokens(uri) {
  const legend = await until(() => vscode.commands.executeCommand("vscode.provideDocumentSemanticTokensLegend", uri));
  const tokens = await until(() => vscode.commands.executeCommand("vscode.provideDocumentSemanticTokens", uri));
  const decoded = [];
  let [line, character] = [0, 0];
  for (let i = 0; i < tokens.data.length; i += 5) {
    const [deltaLine, deltaStart, length, type] = tokens.data.slice(i, i + 4);
    character = deltaLine === 0 ? character + deltaStart : deltaStart;
    line += deltaLine;
    decoded.push([line, character, length, legend.tokenTypes[type]]);
  }
  return decoded;
}

exports.run = async () => {
  const uri = vscode.Uri.joinPath(vscode.workspace.workspaceFolders[0].uri, "test.spec");
  const doc = await vscode.workspace.openTextDocument(uri);
  await vscode.window.showTextDocument(doc);
  assert.strictEqual(doc.languageId, "rpmspec");

  // the grammar: the tags, and the scriptlets as shell, with their macros
  const scopes = await vscode.commands.executeCommand("_workbench.captureSyntaxTokens", uri);
  const scope = (text) => scopes.find((t) => t.c.trim() === text)?.t ?? `no ${text} in ${JSON.stringify(scopes)}`;
  assert.match(scope("Name:"), /entity\.name\.type\.rpmspec/);
  assert.match(scope("%build"), /entity\.name\.namespace\.rpmspec/);
  assert.match(scope("echo"), /meta\.embedded\.block\.shellscript.*support\.function/);

  // the server: its semantic tokens, and its completion
  const tokens = await semanticTokens(uri);
  assert.deepStrictEqual(tokens[0], [0, 0, 5, "type"], JSON.stringify(tokens));
  assert.ok(tokens.some(([line, , , type]) => line === 10 && type === "macro"), JSON.stringify(tokens));
  const completion = await vscode.commands.executeCommand(
    "vscode.executeCompletionItemProvider", uri, new vscode.Position(5, 0),
  );
  assert.ok(completion.items.some((item) => item.label === "URL:"), JSON.stringify(completion.items.map((i) => i.label)));

  // the server restarted
  await vscode.commands.executeCommand("specls.restart");
  assert.deepStrictEqual((await semanticTokens(uri))[0], [0, 0, 5, "type"]);
};
