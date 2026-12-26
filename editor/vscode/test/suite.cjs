// The extension in VS Code: the colors of its grammar, then those of the server, and its completion.
const assert = require("assert");
const vscode = require("vscode");

/** The first truthy result of `f`, tried again until the server answers. VS Code cancels a request when the server restarts. */
async function until(f) {
  for (let i = 0; i < 200; i++) {
    const result = await Promise.resolve(f()).catch((e) => {
      if (e.name !== "Canceled") {
        throw e;
      }
    });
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
  // the options of a continued command, with macros and a condition in them
  for (const option of ["-with-first=", "/first", "-with-second=", "/second", "-with-third", "-with-fourth"]) {
    assert.match(scope(option), /^source\.rpmspec .*constant\.other\.option/, option);
  }
  assert.match(scope("%if"), /keyword\.control\.conditional\.rpmspec/);
  // the braces are brackets, in Lua too, and those of a macro even in what the shell grammar reads as a string
  for (const text of ["{optflags}", "{_libdir}/first", "{ 23 }"]) {
    const open = doc.getText().indexOf(text);
    const editor = vscode.window.activeTextEditor;
    editor.selection = new vscode.Selection(doc.positionAt(open), doc.positionAt(open));
    await vscode.commands.executeCommand("editor.action.jumpToBracket");
    assert.strictEqual(doc.offsetAt(editor.selection.active), doc.getText().indexOf("}", open), text);
  }
  // the Lua code, until the brace of its macro, and not the one of a table
  assert.match(scope("os.remove"), /meta\.embedded\.block\.lua.*support\.function/);
  assert.match(scope("tonumber"), /meta\.embedded\.block\.lua.*support\.function/);
  assert.match(scope("print"), /meta\.embedded\.block\.lua.*support\.function/);
  assert.strictEqual(scope("}%{?dist}"), "source.rpmspec entity.name.function.preprocessor.rpmspec");

  // the server: its semantic tokens, and its completion
  const tokens = await semanticTokens(uri);
  assert.deepStrictEqual(tokens[0], [0, 0, 5, "type"], JSON.stringify(tokens));
  assert.ok(tokens.some(([line, , , type]) => line === 10 && type === "macro"), JSON.stringify(tokens));
  const lua = doc.getText().split("\n").findIndex((line) => line.includes("tonumber"));
  assert.deepStrictEqual(
    tokens.filter(([line]) => line >= lua && line <= lua + 1).map(([, , length, type]) => [length, type]),
    [[3, "parameter"], [3, "macro"]],
  );
  const completion = await vscode.commands.executeCommand(
    "vscode.executeCompletionItemProvider", uri, new vscode.Position(5, 0),
  );
  assert.ok(completion.items.some((item) => item.label === "URL:"), JSON.stringify(completion.items.map((i) => i.label)));

  // a macro file: its language, its colors, and the definitions of its macros in rpm's files
  const macros = vscode.Uri.joinPath(vscode.workspace.workspaceFolders[0].uri, "rpm/macros.d/macros.test");
  const macrosDoc = await vscode.workspace.openTextDocument(macros);
  await vscode.window.showTextDocument(macrosDoc);
  assert.strictEqual(macrosDoc.languageId, "rpm-macros");
  // The capture guesses the language from the file name alone, like .rpmmacros, and not from the path.
  const rpmmacros = vscode.Uri.joinPath(vscode.workspace.workspaceFolders[0].uri, ".rpmmacros");
  const macroScopes = await vscode.commands.executeCommand("_workbench.captureSyntaxTokens", rpmmacros);
  const macroScope = (text) => macroScopes.find((t) => t.c.includes(text))?.t ?? `no ${text} in ${JSON.stringify(macroScopes)}`;
  assert.match(macroScope("%test_dir"), /entity\.name\.function\.rpm-macros/);
  assert.match(macroScope("_bindir"), /entity\.name\.function\.preprocessor\.rpmspec/);
  const definitions = await until(async () => {
    const found = await vscode.commands.executeCommand("vscode.executeDefinitionProvider", macros, new vscode.Position(1, 13));
    return found?.length && found;
  });
  assert.ok(
    definitions.some((d) => (d.uri ?? d.targetUri).path.endsWith("/rpm/macros")),
    JSON.stringify(definitions),
  );

  // the server restarted
  await vscode.commands.executeCommand("specls.restart");
  assert.deepStrictEqual((await semanticTokens(uri))[0], [0, 0, 5, "type"]);

  // a setting, turned into an option of the server, which restarts
  const bumps = async () => {
    const actions = await vscode.commands.executeCommand("vscode.executeCodeActionProvider", uri, new vscode.Range(2, 0, 2, 0));
    return (actions ?? []).filter((a) => a.title.startsWith("Bump the release")).length;
  };
  await until(bumps);
  await vscode.workspace.getConfiguration("specls").update("bumpRelease", false, vscode.ConfigurationTarget.Workspace);
  await until(async () => (await semanticTokens(uri)) && (await bumps()) === 0);
};
