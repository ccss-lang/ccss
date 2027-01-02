/**
 * How an app's code puts ccss classes together on one element.
 *
 * CSS gives a class list no order, so the compiler orders the rules instead: a class passed to a
 * component wins over the component's own, and of two in one list, the later. It has to be told which
 * pairs meet. This reads them from the app's source: every class expression, what's in it in order,
 * and, where a component takes a class from its caller, every class its callers pass.
 *
 * It's read from the source, not run: a class expression is every class it could give. What it can't
 * follow (a class kept in state, a context, `cloneElement`) it leaves out, and that pair keeps the
 * order it would have had.
 *
 * React's and Solid's components are read from their JSX; Svelte's, Vue's and Astro's from their
 * scripts and tags, each file one component. Vue puts a class given to a component on the
 * component's root element by itself, after the root's own, so there the root is read as passed it.
 */
import { existsSync, readFileSync, readdirSync, statSync } from "node:fs"
import { createHash } from "node:crypto"
import { dirname, extname, join, relative, resolve } from "node:path"
import { parseSync } from "vite"
import { COMMENT, SCRIPT, STYLE, TEMPLATE, blank, given, tags, type Code, type Tag } from "./markup.js"

/** A pair of classes that meet, by the names their modules export: the first is to win. */
export interface Use {
  over: string
  under: string
  /** Where the app puts them together: `<path from the root>:<line>:<column>`. */
  at: string
}

/**
 * The classes an expression can give, as it gives them. `seq`: all, in order; `own`, where the first
 * is a component's and the others are passed to it. `alt`: one of them. `table`: an object's, by key
 * (null: under some key). `style`: a `.ccss` module's export. `hole`: whatever the caller passes as
 * that prop, or as a key of it (`classNames.root`). `ref`: what another module exports by `name`, or
 * the key `path` of it.
 */
type Classes =
  | { t: "seq"; of: Classes[]; own?: true }
  | { t: "alt"; of: Classes[] }
  | { t: "table"; of: { key: string | null; is: Classes }[] }
  | { t: "style"; name: string }
  | { t: "hole"; name: string }
  | { t: "ref"; source: string | null; name: string; path?: string[] }

/** A component, by the module it's imported from (null: this one) and its name there; `*`, any there. */
interface Component {
  source: string | null
  name: string
}

/** A class expression, in the top-level declaration `owner`; passed to the component `to` as `prop`, if to one. */
interface Site {
  owner: string
  classes: Classes
  to?: Component & { prop: string }
  at: number
}

/** A component handed its caller's props (`<Button {...rest}>`), but for those named in `but`. */
interface Forward {
  owner: string
  to: Component
  but: string[]
}

interface Module {
  hash: string
  sites: Site[]
  forwards: Forward[]
  /** What each top-level name holds, where it's a class expression. */
  values: Map<string, Classes>
  /** `export { a as b } from` and `export *` (a null name). */
  reexports: { source: string; from: string | null; as: string | null }[]
  /** One name for another: `export default Name`, `export { a as b }`, `const A = memo(B)`. */
  aliases: Map<string, string>
  imports: Map<string, Component>
  lines: number[]
}

const NONE: Classes = { t: "seq", of: [] }
const hole = (name: string): Classes => ({ t: "hole", name })
const some = (of: Classes[]): Classes[] => of.filter((c) => c.t !== "seq" || c.of.length > 0)
const seq = (of: Classes[]): Classes => {
  const kept = some(of)
  return kept.length === 1 ? kept[0] : { t: "seq", of: kept }
}
const alt = (of: Classes[]): Classes => {
  const kept = some(of)
  return kept.length === 0 ? NONE : kept.length === 1 ? kept[0] : { t: "alt", of: kept }
}
/** What `c` is made of. */
const parts = (c: Classes): Classes[] => (c.t === "seq" || c.t === "alt" ? c.of : c.t === "table" ? c.of.map((e) => e.is) : [])
const holds = (c: Classes, what: (c: Classes) => boolean): boolean => what(c) || parts(c).some((x) => holds(x, what))
const says = (c: Classes): boolean => holds(c, (x) => x.t === "style" || x.t === "hole" || x.t === "ref")
const styled = (c: Classes): boolean => holds(c, (x) => x.t === "style" || x.t === "ref")

/** What `c` holds by `key`. */
function pick(c: Classes, key: string): Classes {
  if (c.t === "table") return alt(c.of.filter((e) => e.key === key || e.key === null).map((e) => e.is))
  if (c.t === "ref") return { ...c, path: [...(c.path ?? []), key] }
  if (c.t === "hole") return hole(`${c.name}.${key}`)
  return c.t === "style" ? c : alt(c.of.map((x) => pick(x, key)))
}

/**
 * What a name holds. `node`: a value. `props`: its component's props, but for those named in `but`.
 * `prop`: one of them, or a key of one (`classNames.root`). `part`: what `of` holds by `path`. `or` is
 * its default. `unknown`: a callback's parameter, a loop's variable.
 */
type Held =
  | { t: "node"; is: Node }
  | { t: "props"; but: string[] }
  | { t: "prop"; name: string; or?: Node }
  | { t: "part"; of: Node; path: string[]; or?: Node }
  | { t: "unknown" }

/** A name, in the scope it's declared in, by the scope's offsets. */
interface Binding {
  from: number
  to: number
  held: Held[]
}
type Scope = { from: number; to: number }

type Node = { type: string; start: number; end: number; [key: string]: any }
const isNode = (n: unknown): n is Node => !!n && typeof n === "object" && typeof (n as Node).type === "string"
const isFunction = (n: Node | null | undefined): boolean => /^(Arrow)?Function/.test(n?.type ?? "")
/** `n` without the parentheses and types around it. */
const bare = (n: Node): Node =>
  /^(Parenthesized|TSAs|TSSatisfies|TSNonNull|Chain|Await)Expression$/.test(n.type) ? bare(n.expression ?? n.argument) : n

/** Reads one module's class expressions. */
class Reader {
  readonly sites: Site[] = []
  readonly forwards: Forward[] = []
  readonly values = new Map<string, Classes>()
  readonly reexports: Module["reexports"] = []
  readonly aliases = new Map<string, string>()
  readonly imports = new Map<string, Component>()
  /** Local names of `.ccss` exports. */
  private readonly styles = new Map<string, string>()
  /** Local names of whole `.ccss` modules (`import * as styles`). */
  private readonly namespaces = new Set<string>()
  /** The names declared here, each in every scope it's declared in. */
  private readonly locals = new Map<string, Binding[]>()
  /** The names whose values are being read. */
  private readonly open = new Set<Binding>()
  /** How often a name has been met in its own value: what's read there gives less, and isn't kept. */
  private cycles = 0
  /** What each expression and each name has been read to give. */
  private readonly known = new Map<Node, Classes>()
  private readonly named = new Map<Binding, Classes>()
  private owner = ""

  /**
   * Note a script's imports, exports and declarations. In one that's a component's own (`setup`), a
   * function isn't a component, so what it's called with isn't known.
   */
  declare(body: Node[], setup = false): void {
    for (const n of body) {
      if (n.type === "ImportDeclaration") {
        if (n.importKind === "type") continue
        const source = n.source.value as string
        const ccss = /\.ccss(\?|$)/.test(source)
        for (const s of n.specifiers) {
          const local = s.local.name as string
          if (s.type === "ImportSpecifier") {
            const name = s.imported.name ?? s.imported.value
            if (ccss) this.styles.set(local, name)
            else this.imports.set(local, { source, name })
          } else if (ccss) {
            if (s.type === "ImportNamespaceSpecifier") this.namespaces.add(local)
          } else {
            this.imports.set(local, { source, name: s.type === "ImportDefaultSpecifier" ? "default" : "*" })
          }
        }
      } else if (n.type === "ExportNamedDeclaration" && n.source) {
        for (const s of n.specifiers)
          this.reexports.push({ source: n.source.value, from: s.local.name ?? s.local.value, as: s.exported.name ?? s.exported.value })
      } else if (n.type === "ExportAllDeclaration") {
        this.reexports.push({ source: n.source.value, from: null, as: null })
      } else if (n.type === "ExportNamedDeclaration") {
        for (const s of n.specifiers) this.aliases.set(s.exported.name ?? s.exported.value, s.local.name)
      } else if (n.type === "ExportDefaultDeclaration") {
        const d = n.declaration
        this.aliases.set("default", d.type === "Identifier" ? d.name : (d.id?.name ?? "default"))
      }
    }
    for (const n of body) this.scan(n, { from: 0, to: Infinity }, setup)
  }

  /** Note every name declared in `n`, which is in `scope`, and in a function if `inside`. */
  private scan(n: unknown, scope: Scope, inside: boolean): void {
    if (Array.isArray(n)) return n.forEach((x) => this.scan(x, scope, inside))
    if (!isNode(n)) return
    if (n.type === "FunctionDeclaration" && n.id) this.hold(n.id.name, scope, { t: "node", is: n })
    if (isFunction(n)) {
      scope = { from: n.start, to: n.end }
      // The outermost function's are a component's props; what calls another isn't known.
      if (!inside) (n.params as Node[]).forEach((p, i) => this.bind(p, scope, i === 0 ? { t: "props", but: [] } : { t: "unknown" }))
      else for (const p of n.params as Node[]) this.bind(p, scope, { t: "unknown" })
      inside = true
    } else if (n.type === "BlockStatement" || /^For/.test(n.type)) scope = { from: n.start, to: n.end }
    else if (n.type === "VariableDeclarator") {
      // `export let className`: a prop, in Svelte.
      if (!n.init) this.bind(n.id, scope, inside || n.id.type !== "Identifier" ? { t: "unknown" } : { t: "prop", name: n.id.name })
      else this.bind(n.id, scope, this.isProps(n.init) ? { t: "props", but: this.omitted(n.init) } : { t: "node", is: n.init })
    }
    for (const key in n) if (key !== "type") this.scan(n[key], scope, inside)
    // `composeRenderProps(className, (className, state) => …)`: the callback is given what the first is.
    if (n.type === "CallExpression" && n.arguments.length > 1 && !isFunction(n.arguments[0]) && isFunction(n.arguments[1])) {
      const [value, { params, start, end }] = n.arguments as Node[]
      if (params[0]?.type === "Identifier") this.locals.get(params[0].name)!.find((b) => b.from === start && b.to === end)!.held = [{ t: "node", is: value }]
    }
  }

  /** Note that `name` holds `held` in `scope`. */
  hold(name: string, { from, to }: Scope, held: Held): void {
    const all = this.locals.get(name) ?? []
    const own = all.find((b) => b.from === from && b.to === to)
    if (own) own.held.push(held)
    else this.locals.set(name, [...all, { from, to, held: [held] }])
  }

  /** Note the names the pattern `p` takes from `held`. */
  private bind(p: Node, scope: Scope, held: Held, or?: Node): void {
    if (p.type === "AssignmentPattern") return this.bind(p.left, scope, held, p.right)
    if (p.type === "TSParameterProperty") return this.bind(p.parameter, scope, held, or)
    if (p.type === "Identifier") return this.hold(p.name, scope, or && (held.t === "prop" || held.t === "part") ? { ...held, or } : held)
    if (p.type !== "ObjectPattern") {
      for (const x of p.type === "ArrayPattern" ? (p.elements as (Node | null)[]) : [p.argument as Node | null]) if (x) this.bind(x, scope, { t: "unknown" })
      return
    }
    const names: string[] = []
    for (const x of p.properties as Node[]) {
      if (x.type === "RestElement") this.bind(x.argument, scope, held.t === "props" ? { t: "props", but: [...held.but, ...names] } : held)
      else {
        const key = String(x.key.name ?? x.key.value)
        names.push(key)
        this.bind(x.value, scope, x.computed ? { t: "unknown" } : part(held, key))
      }
    }
  }

  /** Whether the script declares `name` for all of the file. */
  declares(name: string): boolean {
    return this.imports.has(name) || this.styles.has(name) || !!this.locals.get(name)?.some((b) => b.to === Infinity)
  }

  /** What `name` is bound to at the offset `at`: by its innermost scope there. */
  private bound(name: string, at: number): Binding | undefined {
    let found: Binding | undefined
    for (const b of this.locals.get(name) ?? [])
      if (b.from <= at && at < b.to && (!found || b.to - b.from < found.to - found.from)) found = b
    return found
  }

  /** Whether `n` is the component's props, or a hook's answer to them (`usePropsOf(props)`). */
  private isProps(n: Node): boolean {
    n = bare(n)
    if (n.type === "Identifier") return !!this.bound(n.name, n.start)?.held.some((h) => h.t === "props")
    if (n.type === "MemberExpression") return (n.object.type === "ThisExpression" || n.object.name === "Astro") && n.property.name === "props"
    const called = n.type === "CallExpression" && (n.callee.name ?? n.callee.property?.name ?? "")
    if (/^(\$props|defineProps|useAttrs)$/.test(called || "")) return true
    return /^use[A-Z]|props|omit$|^(pick|toRefs|withDefaults)$/i.test(called || "") && n.arguments.some((a: Node) => this.isProps(a))
  }

  /** The props `n` leaves out of its component's, by name (`omit(props, "class")`). */
  private omitted(n: Node): string[] {
    n = bare(n)
    if (n.type === "Identifier") return this.bound(n.name, n.start)?.held.flatMap((h) => (h.t === "props" ? h.but : [])) ?? []
    if (n.type !== "CallExpression") return []
    const names = /omit$/i.test(n.callee.name ?? "") ? n.arguments.flatMap((a: Node) => (a.type === "ArrayExpression" ? a.elements : [a])) : []
    return [...names.filter((a: Node) => a?.type === "Literal").map((a: Node) => String(a.value)), ...n.arguments.filter((a: Node) => this.isProps(a)).flatMap((a: Node) => this.omitted(a))]
  }

  /** The class in the props `n`: its caller's, or that of an object written there. */
  classIn(n: Node): Classes {
    if (!this.isProps(n)) return pick(this.classes(n), "class")
    return this.omitted(n).includes("class") ? NONE : hole("class")
  }

  /** Read every site in `body`, each under the top-level declaration it's in. */
  read(body: Node[]): void {
    for (const n of body) {
      const d = /^Export(Named|Default)Declaration$/.test(n.type) ? (n.declaration ?? n) : n
      const each = d.type === "VariableDeclaration" ? d.declarations : [d]
      for (const x of each as Node[]) {
        this.owner = x.id?.name ?? (n.type === "ExportDefaultDeclaration" ? "default" : "")
        // `memo(Button)`: another name for it.
        const wrapped = x.type === "VariableDeclarator" ? x.init : x
        const inner = wrapped?.type === "CallExpression" ? wrapped.arguments[0] : null
        if (inner?.type === "Identifier" && (this.locals.has(inner.name) || this.imports.has(inner.name)) && this.owner)
          this.aliases.set(this.owner, inner.name)
        if (x.type === "VariableDeclarator" && x.init && x.id.type === "Identifier") {
          const value = this.classes(x.init)
          if (says(value) && !isFunction(x.init)) this.values.set(this.owner, value)
        }
        this.visit(x)
      }
    }
  }

  private visit(n: unknown): void {
    if (Array.isArray(n)) return n.forEach((x) => this.visit(x))
    if (!n || typeof n !== "object" || typeof (n as Node).type !== "string") return
    const node = n as Node
    if (node.type === "JSXOpeningElement") this.element(node)
    // A class expression that isn't an attribute's: held in a variable, returned, passed on.
    else if (node.type === "TemplateLiteral" || node.type === "CallExpression") this.list(node)
    else if (node.type === "Property" && !node.computed && /class/i.test(node.key.name ?? ""))
      this.site(this.classes(node.value), node.value.start)
    for (const key in node) if (key !== "type") this.visit(node[key])
  }

  /** A resolver's call, or one that joins classes (`cx(a, b)`), or a template that does. */
  private list(node: Node): void {
    const joined: Node[] = node.type === "TemplateLiteral" ? node.expressions : node.arguments
    if ((node.callee && this.resolver(node.callee)) || joined.filter((n) => styled(this.classes(n))).length > 1)
      this.site(this.classes(node), node.start)
  }

  private element(node: Node): void {
    const name = node.name as Node
    const tag = name.type === "JSXIdentifier" ? name.name : name.type === "JSXMemberExpression" ? this.head(name) : ""
    const to = /^[a-z]/.test(tag) && name.type === "JSXIdentifier" ? undefined : this.component(tag, name.type === "JSXMemberExpression")
    for (const a of node.attributes as Node[]) {
      if (a.type === "JSXSpreadAttribute") {
        if (to) this.spread(a.argument, to)
        continue
      }
      const value = a.value?.type === "JSXExpressionContainer" ? a.value.expression : a.value
      if (value) this.attribute(String(a.name.name), value, to)
    }
  }

  /** An element's attribute `name`, of the component `to`, or with none of the page's own. */
  attribute(name: string, value: Node, to?: Component): void {
    const classes = this.classes(value)
    const isClass = /class/i.test(name)
    if (!holds(classes, (c) => c.t === "style" || c.t === "ref" || (isClass && c.t === "hole"))) return
    this.site(classes, value.start, to && { ...to, prop: name })
  }

  component(tag: string, member = false): Component {
    const from = this.imports.get(tag)
    // `<Menu.Item>`: some component of the module `Menu` is in.
    if (from) return { source: from.source, name: member ? "*" : from.name }
    return { source: null, name: member ? "*" : tag }
  }

  private head(name: Node): string {
    while (name.type === "JSXMemberExpression") name = name.object
    return name.name
  }

  site(classes: Classes, at: number, to?: Site["to"]): void {
    if (says(classes)) this.sites.push({ owner: this.owner, classes, to, at })
  }

  /** `<Button {...n}>`: the props it's handed, its caller's among them. */
  spread(n: Node, to: Component): void {
    n = bare(n)
    if (n.type !== "Identifier" && this.isProps(n)) this.forward(to, this.omitted(n))
    else if (n.type === "ObjectExpression") {
      for (const p of n.properties as Node[]) {
        if (p.type === "SpreadElement") this.spread(p.argument, to)
        else if (!p.computed) this.attribute(String(p.key.name ?? p.key.value), p.value, to)
      }
    } else if (n.type === "Identifier") {
      const from = this.bound(n.name, n.start)
      if (!from || this.open.has(from)) return
      this.open.add(from)
      for (const h of from.held) {
        if (h.t === "props") this.forward(to, h.but)
        else if (h.t === "node") this.spread(h.is, to)
      }
      this.open.delete(from)
    }
  }

  /** The component `to` is handed this one's props, but for those named in `but`. */
  forward(to: Component, but: string[]): void {
    this.forwards.push({ owner: this.owner, to, but })
  }

  /** The `.ccss` export `n` names, if it names one. */
  private style(n: Node): string | undefined {
    if (n.type === "Identifier") return this.bound(n.name, n.start) ? undefined : this.styles.get(n.name)
    if (n.type === "MemberExpression" && !n.computed && this.namespaces.has(n.object.name)) return n.property.name
  }

  /** The `.ccss` export a call of `n` resolves, held in an object (`styles.root(props)`) or not. */
  private resolver(n: Node): string | undefined {
    const c = n.type === "MemberExpression" && !LISTS.test(n.property.name ?? "") ? this.classes(n) : undefined
    return this.style(n) ?? (c?.t === "style" ? c.name : undefined)
  }

  private held(h: Held): Classes {
    if (h.t === "node") return this.classes(h.is)
    if (h.t === "props" || h.t === "unknown") return NONE
    return alt([h.t === "prop" ? hole(h.name) : h.path.reduce(pick, this.classes(h.of)), this.classes(h.or)])
  }

  /** The classes `n` can give. */
  classes(n: Node | null | undefined): Classes {
    if (!n) return NONE
    const known = this.known.get(n)
    if (known) return known
    const before = this.cycles
    const given = this.given(n)
    if (this.cycles === before) this.known.set(n, given)
    return given
  }

  private given(n: Node): Classes {
    switch (n.type) {
      case "Identifier": {
        const from = this.bound(n.name, n.start)
        if (!from) {
          const style = this.style(n)
          if (style) return { t: "style", name: style }
          const module = this.imports.get(n.name)
          return module ? { t: "ref", ...module } : NONE
        }
        if (this.open.has(from)) {
          this.cycles++
          return NONE
        }
        const known = this.named.get(from)
        if (known) return known
        const before = this.cycles
        this.open.add(from)
        // A value that isn't classes at all (a flag, a count) gives none.
        const all = alt(from.held.map((h) => this.held(h)))
        this.open.delete(from)
        if (this.open.size === 0 || this.cycles === before) this.named.set(from, all)
        return all
      }
      case "Literal":
      case "JSXElement":
      case "JSXFragment":
      case "UnaryExpression":
        return NONE
      case "BinaryExpression":
        return n.operator === "+" ? seq([this.classes(n.left), this.classes(n.right)]) : NONE
      case "TemplateLiteral":
        return seq(n.expressions.map((e: Node) => this.classes(e)))
      case "LogicalExpression":
        return n.operator === "&&" ? this.classes(n.right) : alt([this.classes(n.left), this.classes(n.right)])
      case "ConditionalExpression":
        return alt([this.classes(n.consequent), this.classes(n.alternate)])
      case "ArrayExpression":
        return seq(n.elements.map((e: Node | null) => this.classes(e)))
      case "SpreadElement":
        return this.classes(n.argument)
      case "ObjectExpression": {
        // `cx({ [aStyles]: on })`, or a table of classes one is picked from.
        const keys: Classes[] = []
        const of: { key: string | null; is: Classes }[] = []
        for (const p of n.properties as Node[]) {
          const is = this.classes(p.type === "SpreadElement" ? p.argument : p.value)
          if (p.type === "SpreadElement" && is.t === "table") of.push(...is.of)
          else if (says(is)) of.push({ key: p.type === "SpreadElement" || p.computed ? null : String(p.key.name ?? p.key.value), is })
          if (p.computed) keys.push(this.classes(p.key))
        }
        return seq([...keys, of.length ? { t: "table", of } : NONE])
      }
      case "MemberExpression": {
        const style = this.style(n)
        if (style) return { t: "style", name: style }
        const key = n.computed ? (n.property.type === "Literal" ? String(n.property.value) : null) : String(n.property.name)
        if (this.isProps(n.object)) return key === null ? NONE : hole(key)
        const object = this.classes(n.object)
        return key === null ? object : pick(object, key)
      }
      case "CallExpression":
      case "NewExpression": {
        const callee = n.callee as Node
        // A resolver: its class, then every argument after its variants.
        const style = this.resolver(callee)
        if (style) {
          const passed = some(n.arguments.slice(1).map((a: Node) => this.classes(a)))
          return passed.length ? { t: "seq", of: [{ t: "style", name: style }, ...passed], own: true } : { t: "style", name: style }
        }
        // `[a, b].filter(Boolean).join(" ")`; a function declared here, by what it returns.
        const ofList = callee.type === "MemberExpression" && LISTS.test(callee.property.name ?? "")
        const own = ofList ? this.classes(callee.object) : callee.type === "Identifier" && !this.bound(callee.name, callee.start) ? NONE : this.classes(callee)
        // `useMemo(() => …, [a, b])`, `composeRenderProps(className, (className) => …)`: what the
        // function gives. The arguments beside it are given to it, or are what it depends on: no list.
        const functions = (n.arguments as Node[]).filter(isFunction)
        if (functions.length) return alt([own, ...functions.map((f) => this.classes(f))])
        return seq([own, ...n.arguments.map((a: Node) => this.classes(a))])
      }
      case "FunctionDeclaration":
      case "FunctionExpression":
      case "ArrowFunctionExpression": {
        if (n.body.type !== "BlockStatement") return this.classes(n.body)
        const returned: Classes[] = []
        const walk = (x: unknown): void => {
          if (Array.isArray(x)) return x.forEach(walk)
          if (!x || typeof x !== "object" || typeof (x as Node).type !== "string") return
          const node = x as Node
          if (/Function/.test(node.type)) return
          if (node.type === "ReturnStatement") returned.push(this.classes(node.argument))
          for (const key in node) if (key !== "type") walk(node[key])
        }
        walk(n.body.body)
        return alt(returned)
      }
      case "ParenthesizedExpression":
      case "TSAsExpression":
      case "TSSatisfiesExpression":
      case "TSNonNullExpression":
      case "ChainExpression":
      case "AwaitExpression":
        return this.classes(n.expression ?? n.argument)
      case "SequenceExpression":
        return this.classes(n.expressions.at(-1))
      case "TemplateElement":
        return NONE
      default:
        return NONE
    }
  }
}

/** An array's or a string's methods that give what's in it. */
const LISTS = /^(filter|join|concat|flat|slice|map|reverse|sort|trim|toString|at)$/

/** What `held` holds by `key`. */
function part(held: Held, key: string): Held {
  if (held.t === "props") return held.but.includes(key) ? { t: "unknown" } : { t: "prop", name: key }
  if (held.t === "prop") return { t: "prop", name: `${held.name}.${key}` }
  if (held.t === "node") return { t: "part", of: held.is, path: [key] }
  return held.t === "part" ? { ...held, path: [...held.path, key] } : held
}

/** Each part of a file is parsed where it is in it: a name's scope is an offset in the file. */
const inPlace = ({ text, at }: Code): string => " ".repeat(at) + text

/** The code between the tags of each of `src`'s scripts, and what's in the opening tag; not those of data (`type="application/ld+json"`). */
const scriptsOf = (src: string): (Code & { attributes: string })[] =>
  [...src.matchAll(SCRIPT)]
    .filter((m) => !/\stype\s*=\s*(?!["']?(?:module|text\/(?:java|type)script)\b)/.test(m[1]))
    .map((m) => ({ text: m[2], at: m.index + m[0].length - "</script>".length - m[2].length, attributes: m[1] }))

/** Read the statements `body` of a file that's one component, whatever in it a class is in. */
function readOne(reader: Reader, body: Node[]): void {
  reader.read([{ type: "ExportDefaultDeclaration", start: 0, end: 0, declaration: { type: "BlockStatement", start: 0, end: 0, body } }])
}

/** Note the names `markup`'s own code gives (`{#each rows as row}`): there, they aren't the script's. */
function holdGiven(reader: Reader, markup: string, scope: Scope): void {
  for (const name of given(markup)) reader.hold(name, scope, { t: "unknown" })
}

/** Read the tags of `markup`, whose attributes are JSX's but for how they're written: Svelte's and Astro's. */
function readTags(reader: Reader, markup: string, file: string): void {
  for (const { name: tag, attributes } of tags(markup)) {
    const to = /^[a-z]/.test(tag) ? undefined : reader.component(tag.split(".")[0], tag.includes("."))
    for (const { name, value } of attributes) {
      const only = value.length === 1 && !name ? value[0].text.trim() : ""
      if (only.startsWith("...")) {
        const props = to && expression({ text: only.slice(3), at: value[0].at }, file)
        if (props) reader.spread(props, to)
        continue
      }
      const all = value.map((v) => expression(v, file)).filter((n): n is Node => !!n)
      // `{name}`; Astro's `class:list` is a component's `class`.
      if (all.length) reader.attribute((name || only).replace(/^class:list$/, "class"), all.length === 1 ? all[0] : { ...all[0], type: "ArrayExpression", elements: all }, to)
    }
  }
}

/** Read a `.svelte` file: its scripts, then its tags' attributes. */
function readSvelte(src: string, file: string): Reader {
  const bodies = scriptsOf(src).map((s) => parse(inPlace(s), file + ".ts"))
  const reader = new Reader()
  for (const b of bodies) reader.declare(b)
  for (const b of bodies) readOne(reader, b)
  // Between the scripts, which can be on either side of the tags.
  const code = blank(src, STYLE)
  const markup = blank(blank(code, SCRIPT), COMMENT)
  let from = 0
  for (const to of [...[...code.matchAll(SCRIPT)].flatMap((m) => [m.index, m.index + m[0].length]), src.length]) {
    if (to > from && markup.slice(from, to).trim()) holdGiven(reader, markup.slice(from, to), { from, to })
    from = to
  }
  readTags(reader, markup, file)
  return reader
}

/** Read an `.astro` file: its frontmatter, then its tags' attributes. */
function readAstro(src: string, file: string): Reader {
  const reader = new Reader()
  const fence = /^\s*---[^\n]*\n([\s\S]*?)\n[ \t]*---/.exec(src)
  const start = fence ? fence[0].length : 0
  if (fence) {
    const body = parse(inPlace({ text: fence[1], at: fence[0].indexOf("\n") + 1 }), file + ".ts")
    reader.declare(body, true)
    readOne(reader, body)
  }
  const rest = " ".repeat(start) + src.slice(start)
  // A script here runs in the page, apart from the frontmatter: a module of its own.
  for (const s of scriptsOf(rest)) {
    const own = new Reader()
    const body = parse(inPlace(s), file + ".ts")
    own.declare(body)
    own.read(body)
    reader.sites.push(...own.sites.filter((site) => !site.to))
  }
  const markup = blank(blank(blank(rest, SCRIPT), STYLE), COMMENT)
  holdGiven(reader, markup, { from: start, to: src.length })
  readTags(reader, markup, file)
  return reader
}

/** What a Vue component's scripts say of it, apart from its classes. */
interface VueComponent {
  /** The props it declares, by name: those don't fall through to its root. */
  props: Set<string>
  /** Whether its caller's other attributes go on its root. */
  inherits: boolean
  /** What its template can name, that its scripts don't declare: a `computed`, what `setup` returns. */
  shown: [name: string, is: Node][]
}

function vueComponent(bodies: Node[][]): VueComponent {
  const out: VueComponent = { props: new Set(), inherits: true, shown: [] }
  const types = new Map<string, Node>()
  const keysOf = (n: Node | null | undefined): void => {
    if (!n) return
    if (n.type === "ArrayExpression") for (const e of n.elements) if (e?.type === "Literal") out.props.add(String(e.value))
    if (n.type === "TSIntersectionType") n.types.forEach(keysOf)
    if (n.type === "TSTypeReference") {
      const named = types.get(n.typeName.name)
      types.delete(n.typeName.name) // once: a type can name itself
      keysOf(named)
    }
    if (n.type === "TSInterfaceDeclaration") for (const e of n.extends ?? []) keysOf({ ...e, type: "TSTypeReference", typeName: e.expression })
    for (const p of n.type === "TSInterfaceDeclaration" ? n.body.body : (n.members ?? n.properties ?? []))
      if (p.key && !p.computed) out.props.add(String(p.key.name ?? p.key.value))
  }
  const options = (n: Node): void => {
    for (const p of (n.type === "ObjectExpression" ? n.properties : []) as Node[]) {
      const name = p.key?.name
      if (name === "inheritAttrs" && p.value.value === false) out.inherits = false
      else if (name === "props") keysOf(p.value)
      else if (name === "computed" && p.value.type === "ObjectExpression") {
        for (const c of p.value.properties as Node[]) if (c.key && !c.computed) out.shown.push([String(c.key.name ?? c.key.value), c.value])
      } else if (name === "setup" && p.value.body?.type === "BlockStatement") {
        const given = (p.value.body.body as Node[]).find((s) => s.type === "ReturnStatement")?.argument
        for (const r of given?.type === "ObjectExpression" ? (given.properties as Node[]) : []) if (r.key && !r.computed) out.shown.push([String(r.key.name ?? r.key.value), r.value])
      }
    }
  }
  const visit = (n: unknown): void => {
    if (Array.isArray(n)) return n.forEach(visit)
    if (!isNode(n)) return
    if (n.type === "CallExpression" && n.callee.name === "defineProps") keysOf(n.typeArguments?.params[0] ?? n.arguments[0])
    if (n.type === "CallExpression" && /^define(Options|Component)$/.test(n.callee.name ?? "") && n.arguments[0]) options(n.arguments[0])
    if (n.type === "ExportDefaultDeclaration") options(n.declaration)
    for (const key in n) if (key !== "type") visit(n[key])
  }
  for (const n of bodies.flat()) {
    const d = n.type === "ExportNamedDeclaration" && n.declaration ? n.declaration : n
    if (d.type === "TSInterfaceDeclaration") types.set(d.id.name, d)
    else if (d.type === "TSTypeAliasDeclaration") types.set(d.id.name, d.typeAnnotation)
  }
  visit(bodies)
  return out
}

/** The tags directly in `parent` that are a Vue component's root: one, or each branch of a `v-if`. */
function roots(all: Tag[], parent: Tag | null): Tag[] {
  const top = all.filter((t) => t.parent === parent)
  if (!top.slice(1).every((t) => t.attributes.some((a) => /^v-else(-if)?$/.test(a.name)))) return []
  return top.flatMap((t) => (/^(transition|keep-?alive|template)$/i.test(t.name) ? roots(all, t) : [t]))
}

const camel = (name: string): string => name.replace(/-(\w)/g, (_, c: string) => c.toUpperCase())

/** Read a `.vue` file: its scripts, then its template's tags. */
function readVue(src: string, file: string): Reader {
  const scripts = scriptsOf(blank(src, COMMENT)).map((s) => ({
    setup: /\ssetup\b/.test(s.attributes),
    body: parse(inPlace(s), file + (/lang=.(tsx|jsx)/.test(s.attributes) ? ".tsx" : ".ts")),
  }))
  const reader = new Reader()
  for (const s of scripts) reader.declare(s.body, s.setup)
  for (const s of scripts) readOne(reader, s.body)
  const blocks = blank(blank(blank(src, COMMENT), SCRIPT), STYLE)
  const open = TEMPLATE.exec(blocks)
  if (!open || /\slang=/.test(open[1])) return reader
  const scope = { from: open.index + open[0].length, to: blocks.lastIndexOf("</template>") }
  const markup = blank(" ".repeat(scope.from) + blocks.slice(scope.from, scope.to), /\{\{[\s\S]*?\}\}/g)

  // What the template can name beside the script's own.
  const { props, inherits, shown } = vueComponent(scripts.map((s) => s.body))
  const name = (n: string, held: Held): void => void (reader.declares(n) || reader.hold(n, scope, held))
  for (const [n, is] of shown) reader.hold(n, scope, { t: "node", is })
  for (const n of props) name(n, { t: "prop", name: n })
  name("$props", { t: "props", but: [] })
  name("$attrs", { t: "props", but: [...props] })
  holdGiven(reader, markup, scope)

  const all = tags(markup, true)
  // One whose type is another file's can declare `class` unseen, but then it's used by name.
  const passes = inherits && !props.has("class") && !/\bprops\.class\b|\bclass\s*:\s*\w+[^{}]*\}\s*=\s*(withDefaults\s*\(\s*)?defineProps\b/.test(src)
  const root = new Set(inherits ? roots(all, null) : [])
  for (const tag of all) {
    const is = tag.attributes.find((a) => /^(:|v-bind:)is$/.test(a.name))?.value[0]
    const to = vueTag(reader, is ? is.text.trim() : tag.name)
    const classes: Classes[] = []
    for (const a of tag.attributes) {
      const bound = /^(?::|v-bind:)([\w-]+)/.exec(a.name)
      if (!bound && a.name !== "v-bind") continue
      const prop = bound ? camel(bound[1]) : ""
      // `:class` alone is `:class="class"`.
      const value = a.value.length ? expression(a.value[0], file) : bound && expression({ text: prop, at: tag.at }, file)
      if (!value) continue
      if (prop === "class") classes.push(reader.classes(value))
      else if (!bound) {
        classes.push(reader.classIn(value))
        if (to) reader.spread(value, to)
      } else if (to) reader.attribute(prop, value, to)
    }
    const own = seq(classes)
    const passed = root.has(tag) && passes
    if (passed || classes.length) reader.site(passed ? { t: "seq", of: [own, hole("class")], own: true } : own, tag.at, to && { ...to, prop: "class" })
    if (root.has(tag) && to) reader.forward(to, [...props])
  }
  return reader
}

/** The component a Vue tag is: `<my-button>` is `MyButton` too. None for the page's own elements. */
function vueTag(reader: Reader, tag: string): Component | undefined {
  const pascal = camel(tag).replace(/^\w/, (c) => c.toUpperCase())
  const [head] = tag.split(".")
  const local = [tag, camel(tag), pascal].find((n) => reader.imports.has(n))
  return local ? reader.component(local) : reader.imports.has(head) && head !== tag ? reader.component(head, true) : undefined
}

/** `src`'s statements. Throws where it doesn't parse; an Astro page's frontmatter can `return`. */
function parse(src: string, file: string): Node[] {
  const { program, errors } = parseSync(file, src, /\.[cm]?js$/.test(file) ? { lang: "jsx" } : undefined)
  const error = errors.find((e) => !/^A 'return' statement/.test(e.message))
  if (error) throw new Error(error.message)
  return program.body as unknown as Node[]
}

/** The expression `text`, at the offset `at` of its file; null for what isn't one (`{@attach …}`). */
function expression({ text, at }: Code, file: string): Node | null {
  if (!text.trim()) return null
  try {
    const [n] = parse(`${" ".repeat(Math.max(at - 1, 0))}(${text}\n)`, file + ".ts")
    return n?.type === "ExpressionStatement" ? n.expression : null
  } catch {
    return null
  }
}

const SOURCE = /\.(?:[cm]?[jt]sx?|svelte|vue|astro)$/
const COMPONENTS: Record<string, (src: string, file: string) => Reader> = { ".svelte": readSvelte, ".vue": readVue, ".astro": readAstro }
/** What a source has to mention for its reading to say anything: a class, a component's props handed on, another module's names. */
const MENTIONS = /class|styles|\.ccss|\{\s*\.\.\.|export\s*(?:\*|\{)|\bmemo\(|\bforwardRef\(/i
const SKIPPED = /\.(?:d|test|spec|stories)\.\w+$/
const TRIES = ["", ".tsx", ".ts", ".jsx", ".js", ".svelte", ".mts", ".mjs", "/index.tsx", "/index.ts", "/index.jsx", "/index.js"]

/** What a module says of classes, apart from where in the file. */
function said(m: Module): string {
  const sites = m.sites.map(({ at: _, ...site }) => site)
  return JSON.stringify([sites, m.forwards, [...m.values], m.reexports, [...m.aliases], [...m.imports]])
}

/** The classes an app's sources put together, kept as its files change. */
export class ClassUses {
  private readonly modules = new Map<string, Module>()
  /** Files by the path an import gives, and by an import that's no path (an alias, a package). */
  private readonly resolved = new Map<string, string | null>()
  private readonly aliased = new Map<string, string | null>()

  /** `alias` finds the file of an import that isn't a relative path, as the app's bundler does. */
  constructor(
    private readonly root: string,
    private readonly dirs: string[],
    private readonly alias: (source: string, from: string) => Promise<string | null>,
  ) {}

  /** Read every source under the folders. Those unchanged since are kept. */
  scan(): void {
    this.resolved.clear()
    this.aliased.clear()
    const seen = new Set<string>()
    const walk = (dir: string): void => {
      for (const e of readdirSync(dir, { withFileTypes: true })) {
        if (e.name === "node_modules" || e.name.startsWith(".")) continue
        const path = join(dir, e.name)
        if (e.isDirectory()) walk(path)
        else if (SOURCE.test(e.name) && !SKIPPED.test(e.name)) {
          seen.add(path)
          this.note(path)
        }
      }
    }
    for (const dir of this.dirs) if (existsSync(dir)) walk(dir)
    for (const path of this.modules.keys()) if (!seen.has(path)) this.modules.delete(path)
  }

  /** A source was added or removed: an import that found none may now, and one that did may not. */
  moved(file: string): boolean {
    this.resolved.clear()
    this.aliased.clear()
    return this.note(file)
  }

  /** Whether `file` is one this reads. */
  reads(file: string): boolean {
    return SOURCE.test(file) && !SKIPPED.test(file) && this.dirs.some((d) => !relative(d, file).startsWith(".."))
  }

  /**
   * Read `file`, with `source` its text if it's at hand. One that doesn't parse keeps its last reading.
   * Whether what it says of classes is new.
   */
  note(file: string, source?: string): boolean {
    let src = source
    try {
      src ??= readFileSync(file, "utf-8")
    } catch {
      return this.modules.delete(file)
    }
    const hash = createHash("sha1").update(src).digest("hex")
    const last = this.modules.get(file)
    if (last?.hash === hash) return false
    try {
      let reader = new Reader()
      const component = COMPONENTS[extname(file)]
      if (component) reader = component(src, file)
      else if (MENTIONS.test(src)) {
        const body = parse(src, file)
        reader.declare(body)
        reader.read(body)
      }
      const { sites, forwards, values, reexports, aliases, imports } = reader
      const lines = [0]
      if (sites.length) for (let i = src.indexOf("\n"); i >= 0; i = src.indexOf("\n", i + 1)) lines.push(i + 1)
      const read = { hash, sites, forwards, values, reexports, aliases, imports, lines }
      this.modules.set(file, read)
      return !last || said(last) !== said(read)
    } catch {
      return false // mid-edit
    }
  }

  private resolve(from: string, source: string): string | null {
    if (!source.startsWith(".")) return this.aliased.get(source) ?? null
    const base = resolve(dirname(from), source)
    const known = this.resolved.get(base)
    if (known !== undefined) return known
    let found: string | null = null
    // `./x.js` can be written for `x.ts`.
    for (const b of [base, base.replace(/\.(m?)js(x?)$/, ".$1ts$2")]) {
      for (const t of TRIES) {
        if (found || !existsSync(b + t) || !statSync(b + t).isFile()) continue
        found = b + t
      }
    }
    this.resolved.set(base, found)
    return found
  }

  /** The module and the top-level name `name` of `file` is declared in, through re-exports. */
  private declared(file: string, name: string, seen = new Set<string>()): { file: string; name: string } | null {
    const m = this.modules.get(file)
    if (!m || seen.has(`${file}\0${name}`)) return null
    seen.add(`${file}\0${name}`)
    const own = m.aliases.get(name)
    if (own !== undefined && own !== name) return this.declared(file, own, seen)
    const from = m.imports.get(name)
    if (from) {
      const to = from.source === null ? null : this.resolve(file, from.source)
      return to ? this.declared(to, from.name, seen) : null
    }
    for (const r of m.reexports) {
      if (r.as !== null && r.as !== name) continue
      const to = this.resolve(file, r.source)
      const found = to && this.declared(to, r.from ?? name, seen)
      if (found) return found
    }
    return m.reexports.some((r) => r.as === name) ? null : { file, name }
  }

  /** Find the files of the imports that aren't paths, those not found before. */
  private async resolveAliases(): Promise<void> {
    const wanted = new Map<string, string>()
    const want = (source: string | null, from: string) => {
      if (source !== null && !source.startsWith(".") && !this.aliased.has(source)) wanted.set(source, from)
    }
    const inside = (c: Classes, from: string): void => {
      if (c.t === "ref") want(c.source, from)
      else for (const x of parts(c)) inside(x, from)
    }
    for (const [file, m] of this.modules) {
      for (const s of m.sites) {
        if (s.to) want(s.to.source, file)
        inside(s.classes, file)
      }
      for (const f of m.forwards) want(f.to.source, file)
      for (const r of m.reexports) want(r.source, file)
      for (const c of m.values.values()) inside(c, file)
      // One it hands on by name (`import { A }`, `export { A }`).
      for (const name of m.aliases.values()) want(m.imports.get(name)?.source ?? null, file)
    }
    await Promise.all(
      [...wanted].map(async ([source, from]) => {
        const file = await this.alias(source, from).catch(() => null)
        this.aliased.set(source, file?.split("?")[0] ?? null)
      }),
    )
  }

  /**
   * Every pair of classes that meet, each once. Where two contradict each other the compiler keeps the
   * first, so the surest come first: a class passed to a component's own, then two of one list.
   */
  async uses(): Promise<Use[]> {
    await this.resolveAliases()
    // The classes callers pass, by the component's file, its name there and the prop; the name `*` for
    // a component of the file, not known which.
    type Props = Map<string, Set<string>>
    const passed = new Map<string, Map<string, Props>>()
    const give = (to: { file: string; name: string }, prop: string, names: Iterable<string>): boolean => {
      let owners = passed.get(to.file)
      if (!owners) passed.set(to.file, (owners = new Map()))
      let props = owners.get(to.name)
      if (!props) owners.set(to.name, (props = new Map()))
      let set = props.get(prop)
      if (!set) props.set(prop, (set = new Set()))
      const before = set.size
      for (const n of names) set.add(n)
      return set.size > before
    }
    /** What the callers of `owner` pass as `prop`, by the key of it (`root` of `classNames`; "" for all of it). */
    const taken = (file: string, owner: string, prop: string): [key: string, names: Set<string>][] => {
      const owners = passed.get(file)
      const out: [string, Set<string>][] = []
      for (const props of [owners?.get(owner), owners?.get("*")])
        for (const [p, names] of props ?? []) {
          if (p === prop || prop.startsWith(p + ".")) out.push(["", names])
          else if (p.startsWith(prop + ".")) out.push([p.slice(prop.length + 1), names])
        }
      return out
    }
    // Where each component or value a module names is, found once.
    const targets = new Map<string, { file: string; name: string } | null>()
    const target = (file: string, to: Component): { file: string; name: string } | null => {
      const key = `${file}\0${to.source}\0${to.name}`
      let found = targets.get(key)
      if (found === undefined) {
        const module = to.source === null ? file : this.resolve(file, to.source)
        const at = module && (to.name === "*" ? { file: module, name: "*" } : this.declared(module, to.name))
        targets.set(key, (found = at && this.modules.has(at.file) ? at : null))
      }
      return found
    }
    /** What the `ref` `c` of `file` is, and the module and name it's in. */
    const found = (file: string, c: Classes & { t: "ref" }) => {
      const at = target(file, c)
      const value = at && this.modules.get(at.file)?.values.get(at.name)
      return value ? { at, value: (c.path ?? []).reduce(pick, value) } : null
    }
    type Flat = { t: "seq" | "alt"; of: Flat[]; own?: true } | string[]
    const flat = (c: Classes, file: string, owner: string, depth = 0): Flat => {
      if (c.t === "style") return [c.name]
      if (c.t === "hole") return taken(file, owner, c.name).flatMap(([, names]) => [...names])
      if (c.t === "ref") {
        const to = depth < 8 ? found(file, c) : null
        return to ? flat(to.value, to.at.file, to.at.name, depth + 1) : []
      }
      const of = parts(c).map((x) => flat(x, file, owner, depth))
      return c.t === "seq" ? { ...c, of } : { t: "alt", of }
    }
    const all = (f: Flat): string[] => (Array.isArray(f) ? f : f.of.flatMap(all))
    /** The classes `c` gives, by the key of the object it is ("" for one that's no object). */
    const keyed = (c: Classes, file: string, owner: string, depth = 0): [key: string, names: Iterable<string>][] => {
      if (c.t === "style") return [["", [c.name]]]
      if (c.t === "hole") return taken(file, owner, c.name)
      if (c.t === "ref") {
        const to = depth < 8 ? found(file, c) : null
        return to ? keyed(to.value, to.at.file, to.at.name, depth + 1) : []
      }
      if (c.t !== "table") return c.of.flatMap((x) => keyed(x, file, owner, depth))
      return c.of.flatMap((e) =>
        keyed(e.is, file, owner, depth).map(([key, names]): [string, Iterable<string>] => [[e.key, key].filter(Boolean).join("."), names]),
      )
    }

    let more = true
    while (more) {
      more = false
      for (const [file, m] of this.modules) {
        for (const s of m.sites) {
          if (!s.to) continue
          const given = keyed(s.classes, file, s.owner)
          const to = given.length > 0 && target(file, s.to)
          if (to) for (const [key, names] of given) if (give(to, key ? `${s.to.prop}.${key}` : s.to.prop, names)) more = true
        }
        for (const f of m.forwards) {
          const own = [...(passed.get(file)?.get(f.owner) ?? [])].filter(([prop]) => !f.but.includes(prop.split(".")[0]))
          const to = own.length > 0 && target(file, f.to)
          if (to) for (const [prop, names] of own) if (give(to, prop, names)) more = true
        }
      }
    }

    const out = new Map<string, Use & { sure: boolean }>()
    for (const [file, m] of this.modules) {
      for (const s of m.sites) {
        const meet = (over: string, under: string, sure: boolean): void => {
          const key = `${over}\t${under}`
          if (over === under || (out.has(key) && (out.get(key)!.sure || !sure))) return
          let line = m.lines.findIndex((l) => l > s.at)
          if (line < 0) line = m.lines.length
          const column = s.at - m.lines[line - 1] + 1
          out.set(key, { over, under, at: `${relative(this.root, file)}:${line}:${column}`, sure })
        }
        const pair = (f: Flat): void => {
          if (Array.isArray(f)) return
          f.of.forEach(pair)
          if (f.t === "alt") return
          const lists = f.of.map(all)
          for (let i = 0; i < lists.length; i++)
            for (let j = i + 1; j < lists.length; j++)
              for (const under of lists[i]) for (const over of lists[j]) meet(over, under, !!f.own && i === 0)
        }
        pair(flat(s.classes, file, s.owner))
      }
    }
    const order = (a: Use & { sure: boolean }) => `${a.sure ? 0 : 1}${a.over}\t${a.under}`
    return [...out.values()].sort((a, b) => (order(a) < order(b) ? -1 : 1)).map(({ sure: _, ...use }) => use)
  }
}
