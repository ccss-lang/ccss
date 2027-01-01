<script lang="ts">
  import { theme } from "virtual:ccss-themes"
  import { buttonStyles } from "./button.ccss"
  import { cardStyles } from "./card.ccss"

  let armed = $state(false)
  let palette = $state(theme.current("palette"))
  const next = $derived(palette === "dark" ? "light" : "dark")
  $effect(() => theme.subscribe(() => (palette = theme.current("palette"))))
</script>

<main class={cardStyles}>
  <h1>ccss and Svelte</h1>
  <button class={buttonStyles({ intent: "primary" })} onclick={() => theme.apply("palette", next)}>
    Use the {next} palette
  </button>
  <button class={buttonStyles({ intent: armed ? "danger" : "primary" })} onclick={() => (armed = !armed)}>
    {armed ? "Danger" : "Safe"}
  </button>
</main>
