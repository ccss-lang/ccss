import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { afterEach, describe, expect, it } from "vitest"
import { ClassUses } from "./uses.js"

let dir = ""
afterEach(() => rmSync(dir, { recursive: true, force: true }))

/** An app of `files`, read. */
function app(files: Record<string, string>): ClassUses {
  dir = mkdtempSync(join(tmpdir(), "ccss-uses-"))
  for (const [name, text] of Object.entries(files)) {
    mkdirSync(dirname(join(dir, name)), { recursive: true })
    writeFileSync(join(dir, name), text)
  }
  const uses = new ClassUses(dir, [dir], async (source) => (source.startsWith("@/") ? join(dir, source.slice(2) + ".tsx") : null))
  uses.scan()
  return uses
}

/** The pairs `files` put together, as `winner > other`. */
async function pairs(files: Record<string, string>): Promise<string[]> {
  return (await app(files).uses()).map((u) => `${u.over} > ${u.under}`)
}

const BUTTON = `import { buttonStyles } from "./button.ccss"
export function Button({ size, className, ...rest }) {
  return <button className={buttonStyles({ size }, className)} {...rest} />
}`

describe("which classes the app puts together", () => {
  it("puts a class passed to a component over the component's", async () => {
    expect(
      await pairs({
        "Button.tsx": BUTTON,
        "Page.tsx": `import { Button } from "./Button"; import { tightStyles } from "./page.ccss"
          export const Page = () => <Button className={tightStyles} />`,
      }),
    ).toEqual(["tightStyles > buttonStyles"])
  })

  it("follows an alias, a barrel, memo, and a component that hands its props on", async () => {
    expect(
      await pairs({
        "ui/Button.tsx": BUTTON.replace("./button.ccss", "../button.ccss"),
        "ui/index.ts": `export { Button as Btn } from "./Button"`,
        "Icon.tsx": `import { memo } from "react"; import { Btn } from "./ui"
          function Inner(props) { return <Btn size="s" {...props} /> }
          export const Icon = memo(Inner)`,
        "Page.tsx": `import { Icon } from "@/Icon"; import { tightStyles } from "./page.ccss"
          export const Page = () => <Icon className={tightStyles} />`,
      }),
    ).toEqual(["tightStyles > buttonStyles"])
  })

  it("doesn't pass on a class the component took out of its rest", async () => {
    expect(
      await pairs({
        "Button.tsx": BUTTON,
        "Row.tsx": `import { Button } from "./Button"; import { rowStyles } from "./row.ccss"
          export const Row = ({ className, ...rest }) => <div className={rowStyles({}, className)}><Button {...rest} /></div>`,
        "Page.tsx": `import { Row } from "./Row"; import { tightStyles } from "./page.ccss"
          export const Page = () => <Row className={tightStyles} />`,
      }),
    ).toEqual(["tightStyles > rowStyles"])
  })

  it("keeps each prop's class to where that prop goes", async () => {
    expect(
      await pairs({
        "Slider.tsx": `import { sliderStyles, trackStyles } from "./slider.ccss"
          export const Slider = ({ className, trackClassName }) =>
            <div className={sliderStyles({}, className)}><i className={trackStyles({}, trackClassName)} /></div>`,
        "Page.tsx": `import { Slider } from "./Slider"; import { wideStyles, thinStyles } from "./page.ccss"
          export const Page = () => <Slider className={wideStyles} trackClassName={thinStyles} />`,
      }),
    ).toEqual(["thinStyles > trackStyles", "wideStyles > sliderStyles"])
  })

  it("puts the later of two in a list over the earlier, however the list is made", async () => {
    const list = async (expression: string) =>
      pairs({ "A.tsx": `import { aStyles, bStyles } from "./x.ccss"; import * as x from "./x.ccss"; export const A = ({ on }) => ${expression}` })
    for (const expression of [
      "<i className={aStyles({}, bStyles)} />",
      "<i className={aStyles({}, on && bStyles)} />",
      "<i className={cx(aStyles, on ? bStyles : null)} />",
      "<i className={cx(aStyles, { [bStyles]: on })} />",
      "<i className={`${aStyles} ${bStyles}`} />",
      "<i className={[aStyles, bStyles].join(' ')} />",
      "<i className={x.aStyles({}, x.bStyles)} />",
      "h('i', { className: cx(aStyles, bStyles) })",
    ])
      expect(await list(expression), expression).toEqual(["bStyles > aStyles"])
  })

  it("makes no pair of classes that don't meet", async () => {
    const list = async (expression: string) =>
      pairs({ "A.tsx": `import { aStyles, bStyles } from "./x.ccss"; export const A = ({ on }) => ${expression}` })
    for (const expression of [
      "<i className={on ? aStyles : bStyles} />",
      "<i className={aStyles}><b className={bStyles} /></i>",
      "useMemo(() => aStyles, [aStyles, bStyles])",
    ])
      expect(await list(expression), expression).toEqual([])
  })

  it("tells apart two names for one thing and one name for two", async () => {
    // `composeRenderProps` gives its callback the class it's given, under the same name here.
    const button = `import { composeRenderProps } from "react-aria-components"; import { buttonStyles } from "./button.ccss"
      export const Button = ({ className, ...props }) =>
        <B {...props} className={composeRenderProps(className, (className, state) => buttonStyles(state, className))} />`
    const page = `import { Button } from "./Button"; import { tightStyles } from "./page.ccss"
      export const Page = () => <Button className={tightStyles} />`
    expect(await pairs({ "Button.tsx": button, "Page.tsx": page })).toEqual(["tightStyles > buttonStyles"])

    // Two components, each with a `cls` of its own.
    expect(
      await pairs({
        "A.tsx": `import { aStyles, bStyles, cStyles, dStyles } from "./x.ccss"
          export const A = () => { const cls = bStyles; return <i className={cx(aStyles, cls)} /> }
          export const C = () => { const cls = dStyles; return <i className={cx(cStyles, cls)} /> }`,
      }),
    ).toEqual(["bStyles > aStyles", "dStyles > cStyles"])
  })

  it("reads one class of a table by its key", async () => {
    const list = async (expression: string) =>
      pairs({ "A.tsx": `import { aStyles, bStyles, cStyles } from "./x.ccss"; const s = { a: aStyles, b: bStyles }; export const A = () => ${expression}` })
    expect(await list("<i className={cx(s.a, cStyles)} />")).toEqual(["cStyles > aStyles"])
    expect(await list("<i className={s.a}><b className={s.b} /></i>")).toEqual([])
  })

  it("gives a default class the place of the one passed in", async () => {
    expect(
      await pairs({
        "Button.tsx": `import { buttonStyles, plainStyles } from "./button.ccss"
          export const Button = ({ className = plainStyles }) => <button className={buttonStyles({}, className)} />`,
      }),
    ).toEqual(["plainStyles > buttonStyles"])
  })

  it("takes a list's item for what it is, not for the component's props", async () => {
    expect(
      await pairs({
        "Row.tsx": `import { Button } from "./Button"
          export const Row = ({ options, className }) => <div className={className}>{options.map((option) => <Button {...option} />)}</div>`,
        "Button.tsx": BUTTON,
        "Page.tsx": `import { Row } from "./Row"; import { tightStyles } from "./page.ccss"
          export const Page = () => <Row className={tightStyles} />`,
      }),
    ).toEqual([])
  })

  it("reads a svelte component's tags", async () => {
    expect(
      await pairs({
        "Button.svelte": `<script lang="ts">
  import { buttonStyles } from "./button.ccss"
  let { class: className, size, ...rest } = $props()
</script>
<button class={buttonStyles({ size }, className)} {...rest}><slot /></button>`,
        "Page.svelte": `<script>
  import Button from "./Button.svelte"
  import { tightStyles } from "./page.ccss"
</script>
<Button class={tightStyles} size="m">Go</Button>`,
      }),
    ).toEqual(["tightStyles > buttonStyles"])
  })

  it("reads two classes in one svelte attribute, and leaves the names an {#each} gives", async () => {
    const page = (tags: string) => pairs({ "Page.svelte": `<script>import { aStyles, bStyles } from "./x.ccss"; let row = bStyles</script>\n${tags}` })
    expect(await page(`<i class="{aStyles} plain {row}"></i>`)).toEqual(["bStyles > aStyles"])
    expect(await page(`{#each rows as row}<i class="{aStyles} {row}"></i>{/each}`)).toEqual([])
    expect(await page(`<!-- <i class="{aStyles} {row}"></i> -->`)).toEqual([])
  })

  describe("in a vue component", () => {
    const button = (tags: string, script = "") => `<script setup lang="ts" generic="T extends Record<string, X>">
import { buttonStyles, boxStyles } from "./button.ccss"
${script}
</script>
<template>
  <!-- <i :class="[boxStyles, buttonStyles()]" /> -->
  ${tags}
</template>`
    const page = (tag: string) => `<script setup>
import Button from "./Button.vue"
import { tightStyles } from "./page.ccss"
</script>
<template><main><p v-if="a < b">{{ a < b }}</p>${tag}</main></template>`
    const both = (buttonFile: string, tag = '<Button :class="tightStyles" size="m">Go</Button>') => pairs({ "Button.vue": buttonFile, "Page.vue": page(tag) })

    it("puts the caller's class over the root's, where vue adds it", async () => {
      expect(await both(button(`<button :class="buttonStyles({ size })"><i :class="boxStyles" /></button>`))).toEqual(["tightStyles > buttonStyles"])
      expect(await both(button(`<a v-if="href" :class="buttonStyles()" /><button v-else :class="boxStyles"><slot /></button>`))).toEqual([
        "tightStyles > boxStyles",
        "tightStyles > buttonStyles",
      ])
      // Two roots: vue adds it to neither.
      expect(await both(button(`<i :class="buttonStyles()" /><i :class="boxStyles" />`))).toEqual([])
    })

    it("puts it where a component that takes it itself does", async () => {
      const taken = ["tightStyles > buttonStyles"]
      const inner = (is: string) => `<div :class="boxStyles"><button ${is} /></div>`
      for (const [script, is] of [
        ["const props = defineProps<{ class?: string }>()", ':class="buttonStyles({}, props.class)"'],
        ["interface Props extends Base { class?: string }\nconst props = withDefaults(defineProps<Props>(), {})", ':class="buttonStyles({}, props.class)"'],
        ["import type { Props } from './types'\nconst props = defineProps<Props>()", ':class="buttonStyles({}, $props.class)"'],
        ["const { class: className, ...rest } = defineProps<Props>()", ':class="[buttonStyles(), className]"'],
        ["const props = defineProps({ class: String })\nconst classes = computed(() => cn(buttonStyles(), props.class))", ':class="classes"'],
        ["defineOptions({ inheritAttrs: false })", ':class="buttonStyles()" v-bind="$attrs"'],
        ["defineOptions({ inheritAttrs: false })\nconst attrs = useAttrs()", ':class="buttonStyles({}, attrs.class)"'],
      ])
        expect(await both(button(inner(is), script)), script).toEqual(taken)
    })

    it("follows a component whose root is a component, and one named in kebab case", async () => {
      expect(
        await pairs({
          "Button.vue": button(`<Transition><button :class="buttonStyles()"><i :class="iconClass" /></button></Transition>`, "defineProps<{ iconClass?: string }>()"),
          "Icon.vue": `<script setup>import Button from "./Button.vue"; import { iconStyles } from "./icon.ccss"</script>
            <template><Button :class="iconStyles" /></template>`,
          "Page.vue": `<script setup>import MyIcon from "./Icon.vue"; import { tightStyles, thinStyles } from "./page.ccss"</script>
            <template><my-icon :class="tightStyles" :icon-class="thinStyles" /></template>`,
        }),
      ).toEqual(["iconStyles > buttonStyles", "tightStyles > buttonStyles", "tightStyles > iconStyles"])
    })

    it("hands a declared prop on by name, and leaves out one that's omitted", async () => {
      const slider = (is: string) => ({
        "Slider.vue": button(`<div><Track ${is} /></div>`, 'import Track from "./Track.vue"\nconst props = defineProps<{ trackClass?: string }>()\nconst rest = reactiveOmit(props, "trackClass")'),
        "Track.vue": `<script setup>import { trackStyles } from "./track.ccss"; const props = defineProps(["trackClass"])</script><template><i :class="trackStyles({}, trackClass)" /></template>`,
        "Page.vue": `<script setup>import Slider from "./Slider.vue"; import { thinStyles } from "./page.ccss"</script><template><Slider :track-class="thinStyles" /></template>`,
      })
      expect(await pairs(slider(':track-class="trackClass"'))).toEqual(["thinStyles > trackStyles"])
      expect(await pairs(slider(":trackClass"))).toEqual(["thinStyles > trackStyles"])
      expect(await pairs(slider('v-bind="props"'))).toEqual(["thinStyles > trackStyles"])
      expect(await pairs(slider('v-bind="rest"'))).toEqual([])
    })

    it("reads a list, but not the names a v-for or a slot gives", async () => {
      const list = (tag: string) => pairs({ "A.vue": button(tag, "const row = boxStyles") })
      expect(await list(`<i class="plain" :class="[buttonStyles(), { [row]: on }]" />`)).toEqual(["boxStyles > buttonStyles"])
      expect(await list(`<i v-for="(row, i) in rows" :class="[buttonStyles(), row]" />`)).toEqual([])
      expect(await list(`<List #item="{ row }"><i :class="[buttonStyles(), row]" /></List>`)).toEqual([])
    })

    it("goes through a wrapper that says nothing of classes", async () => {
      expect(
        await pairs({
          "Button.vue": button(`<button :class="buttonStyles()" />`),
          "Wrap.vue": `<script setup>import Button from "./Button.vue"</script><template><Button /></template>`,
          "Page.vue": `<script setup>import Wrap from "./Wrap.vue"; import { tightStyles } from "./page.ccss"</script><template><Wrap :class="tightStyles" /></template>`,
        }),
      ).toEqual(["tightStyles > buttonStyles"])
    })

    it("reads the options api's computed classes", async () => {
      expect(
        await both(`<script>
import { buttonStyles } from "./button.ccss"
export default { props: { size: String }, computed: { classes() { return buttonStyles({ size: this.size }) } } }
</script>
<template><button :class="classes" /></template>`),
      ).toEqual(["tightStyles > buttonStyles"])
    })
  })

  it("reads an astro component's frontmatter and tags", async () => {
    const astro = (button: string, tag = "<Button class={tightStyles}>Go</Button>") =>
      pairs({
        "Button.astro": `---
import { buttonStyles } from "./button.ccss"
interface Props { class?: string }
const { class: className, ...rest } = Astro.props as Props
if (!className) return new Response(null)
---
<!doctype html>
${button}
<style>.a > .b { color: red }</style>`,
        "Page.astro": `---
import Button from "./Button.astro"
import { tightStyles } from "./page.ccss"
---
<main>{/* <i class:list={[a, b]} /> */}
  {rows.map((row) => ${tag})}
</main>`,
      })
    const taken = ["tightStyles > buttonStyles"]
    expect(await astro("<button class={buttonStyles({}, className)} {...rest}><slot /></button>")).toEqual(taken)
    expect(await astro("<button class:list={[buttonStyles(), className]}><br><slot /></button>")).toEqual(taken)
    expect(await astro("<button class={`${buttonStyles()} ${className}`} />")).toEqual(taken)
    expect(await astro("<button class={buttonStyles({}, className)} />", "<Button class:list={[{ [tightStyles]: on }]} />")).toEqual(taken)
    expect(await astro("<button class={buttonStyles({}, className)} />", "<Button class={row} />")).toEqual([])
    expect(await astro("<button class={buttonStyles()} />")).toEqual([])
    expect(await astro("<button />\n<script>import { aStyles, bStyles } from './x.ccss'; el.className = `${aStyles} ${bStyles}`</script>")).toEqual(["bStyles > aStyles"])
  })

  it("reads the tags in another's braces", async () => {
    const names = 'import { aStyles, bStyles } from "./x.ccss"; import Row from "./Row.svelte"'
    expect(await pairs({ "A.astro": `---\n${names}\n---\n<Row icon={<i class={[aStyles, bStyles]} />}>x</Row>` })).toEqual(["bStyles > aStyles"])
  })

  it("reads a file broken off anywhere in reasonable time", async () => {
    const t = performance.now()
    await pairs({ "A.svelte": '<i a="'.repeat(10_000), "B.svelte": `<i a="${"x".repeat(60_000)}">` })
    expect(performance.now() - t).toBeLessThan(2000)
  })

  it("reads the rest of a file with an attribute or a script that isn't code", async () => {
    const list = "<i class={[aStyles, bStyles]}></i>"
    const both = ["bStyles > aStyles"]
    const names = 'import { aStyles, bStyles } from "./x.ccss"'
    expect(await pairs({ "A.svelte": `<script>${names}</script><p {@attach grow}>${list}</p>` })).toEqual(both)
    expect(await pairs({ "A.astro": `---\n${names}\n---\n<script type="text/vnd.mermaid">flowchart LR</script>${list}` })).toEqual(both)
    expect(await pairs({ "A.astro": `---\n${names}\n---\n<script is:inline src="/x.js" />${list}<script>go()</script>` })).toEqual(both)
  })

  it("follows a class from an astro page into a react component", async () => {
    expect(
      await pairs({
        "Button.tsx": BUTTON,
        "Page.astro": `---\nimport { Button } from "./Button"\nimport { tightStyles } from "./page.ccss"\n---\n<Button className={tightStyles} client:load />`,
      }),
    ).toEqual(["tightStyles > buttonStyles"])
  })

  it("says where the app does it", async () => {
    const [use] = await app({ "A.tsx": `import { aStyles, bStyles } from "./x.ccss"\n\nexport const A = () => <i className={cx(aStyles, bStyles)} />` }).uses()
    expect(use.at).toMatch(/^A\.tsx:3:\d+$/)
  })

  it("tells an edit that changes what meets from one that doesn't", async () => {
    const uses = app({ "Button.tsx": BUTTON })
    const file = join(dir, "Button.tsx")
    expect(uses.note(file, "// a comment\n" + BUTTON)).toBe(false)
    expect(uses.note(file, BUTTON + "<")).toBe(false)
    expect(uses.note(file, BUTTON.replace("className)", "undefined)"))).toBe(true)
  })
})
