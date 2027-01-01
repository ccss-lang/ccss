// Runs `ccss --lsp`, the project's own compiler, for each project with a `.ccss` file open.
import { type ExtensionContext, type OutputChannel, type TextDocument, Uri, commands, window, workspace } from "vscode"
import { LanguageClient, type Middleware } from "vscode-languageclient/node"
import { findCompiler, projectRoot } from "./project"

interface Server {
  client: LanguageClient
  /** Settles when the client has started, or couldn't: before that it can't be stopped. */
  started: Promise<void>
}

/** A server for each project, by its folder. */
const servers = new Map<string, Server>()
/** The project of each document asked about, which takes reading folders to find. */
const roots = new Map<string, string | undefined>()
/** The projects the user has been told have no compiler. */
const told = new Set<string>()
let output: OutputChannel

export function activate(context: ExtensionContext): void {
  output = window.createOutputChannel("CCSS")
  context.subscriptions.push(
    output,
    commands.registerCommand("ccss.restart", restart),
    commands.registerCommand("ccss.showOutput", () => output.show()),
    workspace.onDidOpenTextDocument(serve),
    workspace.onDidGrantWorkspaceTrust(restart),
    workspace.onDidChangeWorkspaceFolders(restart),
    workspace.onDidChangeConfiguration((change) => {
      if (["ccss.path", "ccss.format.printWidth"].some((name) => change.affectsConfiguration(name))) return restart()
    }),
  )
  workspace.textDocuments.forEach(serve)
}

export async function deactivate(): Promise<void> {
  const all = [...servers.values()]
  servers.clear()
  await Promise.all(all.map(async ({ client, started }) => {
    await started
    if (client.needsStop()) await client.stop()
  }))
}

async function restart(): Promise<void> {
  roots.clear()
  told.clear()
  await deactivate()
  workspace.textDocuments.forEach(serve)
}

function rootOf(uri: Uri): string | undefined {
  const key = uri.toString()
  if (!roots.has(key)) roots.set(key, projectRoot(uri.fsPath, workspace.getWorkspaceFolder(uri)?.uri.fsPath))
  return roots.get(key)
}

/** Start the server of the project `document` is in, unless it's running. */
function serve(document: TextDocument): void {
  // The compiler is a program of the workspace's: not one to run before the user trusts it.
  if (document.languageId !== "ccss" || document.uri.scheme !== "file" || !workspace.isTrusted) return
  const root = rootOf(document.uri)
  if (!root) {
    output.appendLine(`${document.uri.fsPath}: no language server, as it's in no open folder and there's no ccss.json above it`)
    return
  }
  if (servers.has(root)) return
  const config = workspace.getConfiguration("ccss", Uri.file(root))
  const command = findCompiler(root, config.get("path", ""))
  if (!command) return void noCompiler(root)
  const args = ["--lsp", "--print-width", String(config.get("format.printWidth", 80))]
  output.appendLine(`${root}: ${[command, ...args].join(" ")}`)
  const client = new LanguageClient("ccss", "CCSS", { command, args, options: { cwd: root } }, {
    documentSelector: [{ scheme: "file", language: "ccss", pattern: `${root.replace(/[[{*?]/g, "[$&]")}/**` }],
    workspaceFolder: { uri: Uri.file(root), name: root, index: 0 },
    outputChannel: output,
    middleware: only((uri) => rootOf(uri) === root),
  })
  // What went wrong with one that doesn't start is shown by the client.
  servers.set(root, { client, started: client.start().catch(() => {}) })
}

async function noCompiler(root: string): Promise<void> {
  if (told.has(root)) return
  told.add(root)
  const why = `No ccss compiler for ${root}, so its .ccss files have highlighting alone. Install @ccss-lang/vite-plugin there, or name a compiler in the setting ccss.path; then restart the language server.`
  output.appendLine(why)
  const [settings, again] = ["Open Settings", "Restart Language Server"]
  const chosen = await window.showWarningMessage(why, settings, again)
  if (chosen === settings) await commands.executeCommand("workbench.action.openSettings", "ccss.path")
  if (chosen === again) await restart()
}

/**
 * Keeps a server to the documents of its own project: one inside another's folder matches the
 * selectors of both, and would have everything twice.
 */
function only(owns: (uri: Uri) => boolean): Middleware {
  const kept = [
    "didOpen", "didChange", "didSave", "didClose",
    "provideCompletionItem", "provideHover", "provideDefinition", "provideReferences", "provideDocumentSymbols",
    "provideCodeActions", "provideDocumentFormattingEdits", "provideRenameEdits", "prepareRename", "provideDocumentColors",
  ] satisfies (keyof Middleware)[]
  // Each is given the document, or a change to it, first, and last the function that asks the server.
  const keep = (about: TextDocument | { document: TextDocument }, ...rest: unknown[]) => {
    const next = rest.pop() as (...args: unknown[]) => unknown
    return owns("document" in about ? about.document.uri : about.uri) ? next(about, ...rest) : Promise.resolve()
  }
  return Object.fromEntries(kept.map((name) => [name, keep]))
}
