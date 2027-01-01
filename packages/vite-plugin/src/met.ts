/**
 * The class lists a page's elements have, checked in dev for two classes nothing orders.
 *
 * {@link ClassUses} reads which classes the app puts on one element from its code. Where the code
 * can't be followed (a class through a store, a spread the reader doesn't trace), the pair gets no
 * order, and dev and production can each draw it their own way. The page shows such a pair: each
 * `.ccss` module dev serves imports {@link MET_CLIENT}, which sends the dev server every class list
 * it hasn't sent, and the compiler says which hold two components' classes that set a property alike
 * with no order between them. A production build has none of this.
 */
import { execFile } from "node:child_process"

export const MET_ID = "virtual:ccss-met"
export const RESOLVED_MET_ID = "\0" + MET_ID
export const MET_EVENT = "ccss:met"

/**
 * The module in the page. A list with one component's classes alone (`button button--size-l`) isn't
 * sent. Elements in a shadow root aren't seen.
 */
export const MET_CLIENT = `
if (import.meta.hot && typeof document !== "undefined") {
  const seen = new Set()
  let fresh = []
  // With the server gone a send is an error in the console; once it's back, Vite reloads the page.
  let gone = false
  import.meta.hot.on("vite:ws:disconnect", () => (gone = true))
  const send = () => {
    if (!gone) import.meta.hot.send(${JSON.stringify(MET_EVENT)}, fresh)
    fresh = []
  }
  const read = (element) => {
    const list = element.getAttribute("class")
    if (!list || seen.has(list)) return
    seen.add(list)
    const components = new Set(list.trim().split(/\\s+/).map((name) => name.split("--")[0]))
    if (components.size > 1 && fresh.push(list) === 1) setTimeout(send, 100)
  }
  const readAll = (node) => {
    if (node.nodeType !== Node.ELEMENT_NODE) return
    read(node)
    node.querySelectorAll("[class]").forEach(read)
  }
  new MutationObserver((records) => {
    for (const record of records) {
      if (record.type === "attributes") read(record.target)
      else record.addedNodes.forEach(readAll)
    }
  }).observe(document, { subtree: true, childList: true, attributes: true, attributeFilter: ["class"] })
  readAll(document.documentElement)
}
`

/** Two classes on one element that nothing orders, by export name: the compiler's `UNORDERED` line. */
export interface Unordered {
  /** The one later in the class list. */
  later: string
  earlier: string
  /** A property both set. */
  prop: string
  /** The class list they're in. */
  list: string
}

/**
 * Ask the compiler which classes of `met`, the page's class lists, nothing orders, given `uses`, the
 * pairs the app's code does (`<over>\t<under>`). A `--build` with no jobs: it writes no file, so a
 * save it runs beside is still built, and compared, by its own hot update.
 */
export function askUnordered(binary: string, args: string[], uses: string[], met: Iterable<string>): Promise<Unordered[]> {
  const lines = [...uses.map((u) => `USE\t${u}`), ...[...met].map((list) => `MET\t${list}`)]
  return new Promise((done, fail) => {
    const child = execFile(binary, ["--build", "--dev", ...args], { maxBuffer: 64 << 20 }, (error, stdout) => {
      if (error) return fail(error)
      const found = stdout.split("\n").filter((line) => line.startsWith("UNORDERED\t"))
      done(
        found.map((line) => {
          const [, later, earlier, prop, list] = line.split("\t")
          return { later, earlier, prop, list }
        }),
      )
    })
    child.stdin?.on("error", () => {}) // the exit code says why
    child.stdin?.end(lines.join("\n") + "\n")
  })
}
