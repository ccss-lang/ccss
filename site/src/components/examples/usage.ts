// button.ccss as each framework uses it, and as plain TypeScript does, in the tab order of the code
// box. A tab's label is the one the docs' framework tabs have.

export const usage = [
  {
    label: "React",
    lang: "tsx",
    code: `import { buttonStyles } from "./button.ccss"

export const Save = () => (
  <button className={buttonStyles({ look: "solid" })}>
    Save
  </button>
)`,
  },
  {
    label: "Vue",
    lang: "vue",
    code: `<script setup lang="ts">
import { buttonStyles } from "./button.ccss"
</script>

<template>
  <button :class="buttonStyles({ look: 'solid' })">
    Save
  </button>
</template>`,
  },
  {
    label: "Svelte",
    lang: "svelte",
    code: `<script lang="ts">
  import { buttonStyles } from "./button.ccss"
</script>

<button class={buttonStyles({ look: "solid" })}>
  Save
</button>`,
  },
  {
    label: "Solid",
    lang: "tsx",
    code: `import { buttonStyles } from "./button.ccss"

export const Save = () => (
  <button class={buttonStyles({ look: "solid" })}>
    Save
  </button>
)`,
  },
  {
    label: "TypeScript",
    lang: "ts",
    code: `import { buttonStyles } from "./button.ccss"

const save = document.createElement("button")
save.className = buttonStyles({ look: "solid" })
save.textContent = "Save"
document.body.append(save)`,
  },
] as const
