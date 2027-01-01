import { useState, useSyncExternalStore } from "react"
import { theme } from "virtual:ccss-themes"
import { buttonStyles } from "./button.ccss"
import { cardStyles } from "./card.ccss"

export function App() {
  const [armed, setArmed] = useState(false)
  const palette = useSyncExternalStore(theme.subscribe, () => theme.current("palette"))
  const next = palette === "dark" ? "light" : "dark"

  return (
    <main className={cardStyles}>
      <h1>ccss and React</h1>
      <button className={buttonStyles({ intent: "primary" })} onClick={() => theme.apply("palette", next)}>
        Use the {next} palette
      </button>
      <button className={buttonStyles({ intent: armed ? "danger" : "primary" })} onClick={() => setArmed(!armed)}>
        {armed ? "Danger" : "Safe"}
      </button>
    </main>
  )
}
