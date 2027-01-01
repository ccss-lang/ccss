import { createSignal, onSettled } from "solid-js"
import { theme } from "virtual:ccss-themes"
import { buttonStyles } from "./button.ccss"
import { cardStyles } from "./card.ccss"

export function App() {
  const [armed, setArmed] = createSignal(false)
  const [palette, setPalette] = createSignal(theme.current("palette"))
  const next = () => (palette() === "dark" ? "light" : "dark")
  onSettled(() => theme.subscribe(() => setPalette(theme.current("palette"))))

  return (
    <main class={cardStyles}>
      <h1>ccss and Solid</h1>
      <button class={buttonStyles({ intent: "primary" })} onClick={() => theme.apply("palette", next())}>
        Use the {next()} palette
      </button>
      <button class={buttonStyles({ intent: armed() ? "danger" : "primary" })} onClick={() => setArmed(!armed())}>
        {armed() ? "Danger" : "Safe"}
      </button>
    </main>
  )
}
