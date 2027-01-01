// Run inside VS Code by tools/vscode-check.mjs, which writes the workspace: the extension as a
// person has it, asked through VS Code's own commands and typed into.
const assert = require("node:assert/strict")
const { appendFileSync, existsSync } = require("node:fs")
const { join } = require("node:path")
const { Position, Range, Selection, Uri, WorkspaceEdit, commands, extensions, languages, window, workspace } = require("vscode")

const run = (command, ...args) => commands.executeCommand(command, ...args)
const uri = (path) => Uri.file(join(workspace.workspaceFolders[0].uri.fsPath, path))
const say = (line) => appendFileSync(process.env.CCSS_CHECK_LOG, line + "\n")

/** What `get` gives once `ok` says so: the server answers in its own time. */
async function until(what, get, ok, ms = 10_000) {
  let last
  for (const end = Date.now() + ms; Date.now() < end; await new Promise((done) => setTimeout(done, 50))) {
    last = await get()
    if (ok(last)) return last
  }
  assert.fail(`${what}: ${JSON.stringify(last)}`)
}

/** The place after `text` in a document, or `back` characters before that. */
function after(document, text, back = 0) {
  const at = document.getText().indexOf(text)
  assert.notEqual(at, -1, `${text} isn't in ${document.fileName}`)
  return document.positionAt(at + text.length - back)
}

const open = async (path) => (await window.showTextDocument(await workspace.openTextDocument(uri(path)))).document
const messages = (at) => languages.getDiagnostics(at).map((d) => d.message)
const labels = (list) => list.items.map((item) => (typeof item.label === "string" ? item.label : item.label.label))

/** Replaces the document's text, leaving the cursor where the text has a `|`. */
async function set(document, text) {
  const cursor = text.indexOf("|")
  const edit = new WorkspaceEdit()
  edit.replace(document.uri, new Range(new Position(0, 0), document.positionAt(document.getText().length)), text.replace("|", ""))
  await workspace.applyEdit(edit)
  const at = document.positionAt(cursor)
  window.activeTextEditor.selection = new Selection(at, at)
}

const tests = {
  async "a .ccss file is ccss, and starts the extension"() {
    const card = await open("src/card.ccss")
    assert.equal(card.languageId, "ccss")
    await until("active", () => extensions.getExtension("ccss.ccss").isActive, Boolean)
  },
  async "the build's errors, and a quick fix"() {
    const card = await open("src/card.ccss")
    const [found] = await until("diagnostics", () => languages.getDiagnostics(card.uri), (d) => d.length === 1)
    assert.match(found.message, /unknown custom property `--acent`.*did you mean `--accent`/)
    const [fix] = await until("quick fix", () => run("vscode.executeCodeActionProvider", card.uri, found.range), (a) => a.length)
    await workspace.applyEdit(fix.edit)
    await until("fixed", () => messages(card.uri), (m) => m.length === 0)
  },
  async "hover, go to definition, references"() {
    const card = await open("src/card.ccss")
    const at = after(card, "focus-ring", 3)
    const [hover] = await run("vscode.executeHoverProvider", card.uri, at)
    assert.match(hover.contents[0].value, /outline/)
    const [definition] = await run("vscode.executeDefinitionProvider", card.uri, at)
    assert.equal((definition.targetUri ?? definition.uri).fsPath, uri("src/base.ccss").fsPath)
    const places = await run("vscode.executeReferenceProvider", card.uri, at)
    // A project's server reads every .ccss file in its folder, an inner project's too.
    assert.deepEqual(places.map((p) => p.uri.path.split("/").pop()).sort(), ["base.ccss", "card.ccss", "panel.ccss"])
  },
  async "rename a custom property in every file"() {
    const theme = await open("src/theme.ccss")
    const edit = await run("vscode.executeDocumentRenameProvider", theme.uri, after(theme, "--accent", 2), "--brand")
    assert.deepEqual(edit.entries().map(([at, edits]) => [at.path.split("/").pop(), edits.length]).sort(), [["card.ccss", 1], ["theme.ccss", 1]])
  },
  async "outline, colors, and a class by its name"() {
    const card = await open("src/card.ccss")
    const symbols = await run("vscode.executeDocumentSymbolProvider", card.uri)
    assert.deepEqual(symbols.map((s) => s.name), [".card"])
    const colors = await run("vscode.executeDocumentColorProvider", card.uri)
    assert.equal(colors.length, 1)
    const found = await run("vscode.executeWorkspaceSymbolProvider", "focus")
    assert.deepEqual(found.map((s) => s.name), [".focus-ring"])
  },
  async "formatting, to ccss.format.printWidth"() {
    const wide = await open("src/wide.ccss")
    const format = async () => {
      const edits = await run("vscode.executeFormatDocumentProvider", wide.uri, { tabSize: 8, insertSpaces: false })
      const edit = new WorkspaceEdit()
      edit.set(wide.uri, edits ?? [])
      await workspace.applyEdit(edit)
      return wide.getText()
    }
    const line = "  transition: color 150ms ease, background-color 150ms ease;"
    assert.equal(await format(), `.wide {\n${line}\n}\n`)
    await workspace.getConfiguration("ccss").update("format.printWidth", 40)
    // The server starts again for the new width.
    await until("narrower", format, (text) => text === ".wide {\n  transition: color 150ms ease,\n    background-color 150ms ease;\n}\n")
    await workspace.getConfiguration("ccss").update("format.printWidth", undefined)
    await until("as before", format, (text) => text.includes(line))
  },
  async "completion replaces the name typed, its hyphens too"() {
    const typed = await open("src/typed.ccss")
    for (const [before, accept, text] of [
      [".typed {\n  @compose {\n    focus-r|\n  }\n}\n", "focus-ring", "    focus-ring\n"],
      [".typed {\n  color: var(--acc|);\n}\n", "--accent", "var(--accent);"],
      [".typed {\n  background-co|\n}\n", "background-color", "  background-color\n"],
    ]) {
      await set(typed, before)
      const at = window.activeTextEditor.selection.active
      await until(accept, () => run("vscode.executeCompletionItemProvider", typed.uri, at), (list) => labels(list).includes(accept))
      await until(`${accept} accepted`, async () => {
        await run("editor.action.triggerSuggest")
        await new Promise((done) => setTimeout(done, 300))
        await run("acceptSelectedSuggestion")
        return typed.getText()
      }, (now) => now.includes(text))
    }
  },
  async "typing: brackets, indentation, comments, a name selected whole"() {
    const typed = await open("src/typed.ccss")
    await set(typed, "|")
    for (const key of ".a {\ncolor: red;") await run("type", { text: key })
    assert.equal(typed.getText(), ".a {\n  color: red;\n}")
    await run("editor.action.commentLine")
    assert.equal(typed.getText(), ".a {\n  // color: red;\n}")
    await run("editor.action.commentLine")
    await set(typed, ".a { color: var(--bor|der-color); }\n")
    assert.equal(typed.getText(typed.getWordRangeAtPosition(window.activeTextEditor.selection.active)), "--border-color")
  },
  async "a project inside another has a server of its own, and everything once"() {
    const inner = await open("packages/ui/src/panel.ccss")
    // `focus-ring` is the outer project's class.
    const [found] = await until("diagnostics", () => messages(inner.uri), (m) => m.length === 1)
    assert.match(found, /unknown composed class 'focus-ring'/)
    const hovers = await run("vscode.executeHoverProvider", inner.uri, after(inner, ".panel", 2))
    assert.ok(hovers.length <= 1, JSON.stringify(hovers))
    const symbols = await run("vscode.executeDocumentSymbolProvider", inner.uri)
    assert.deepEqual(symbols.map((s) => s.name), [".panel"])
  },
  async "colors, with VS Code's theme"() {
    const card = await open("src/card.ccss")
    const tokens = await run("_workbench.captureSyntaxTokens", card.uri)
    const scope = (text) => tokens.find((t) => t.c === text)?.t
    assert.match(scope("card"), /entity\.other\.attribute-name\.class\.css/)
    assert.match(scope("focus-ring"), /entity\.other\.attribute-name\.class\.css/)
    assert.match(scope("color"), /support\.type\.property-name\.css/)
    assert.match(scope("intent"), /entity\.name\.type\.variant\.ccss/)
  },
  async "restarting the server"() {
    const card = await open("src/card.ccss")
    await run("ccss.restart")
    await until("hover", () => run("vscode.executeHoverProvider", card.uri, after(card, "focus-ring", 3)), (h) => h.length === 1)
  },
}

// Run with nothing trusted, where the workspace's own settings name a program to run.
const untrusted = {
  async "an untrusted workspace has highlighting, and runs nothing"() {
    assert.equal(workspace.isTrusted, false)
    const card = await open("src/card.ccss")
    await until("active", () => extensions.getExtension("ccss.ccss").isActive, Boolean)
    await run("ccss.restart")
    await new Promise((done) => setTimeout(done, 1000))
    assert.deepEqual(await run("vscode.executeHoverProvider", card.uri, after(card, "focus-ring", 3)), [])
    assert.equal(existsSync(process.env.CCSS_CHECK_RAN), false, "the workspace's program ran")
    const tokens = await run("_workbench.captureSyntaxTokens", card.uri)
    assert.ok(tokens.some((t) => t.c === "focus-ring" && /attribute-name\.class/.test(t.t)))
  },
}

exports.run = async () => {
  let failed = 0
  const now = process.env.CCSS_CHECK_RAN ? untrusted : tests
  for (const [name, test] of Object.entries(now)) {
    try {
      await test()
      say(`  ok  ${name}`)
    } catch (error) {
      failed++
      say(`FAIL  ${name}\n      ${String(error.stack).replaceAll("\n", "\n      ")}`)
    }
  }
  if (failed) throw new Error(`${failed} of ${Object.keys(now).length} failed`)
}
