import { theme } from "virtual:ccss-themes"
import { buttonStyles } from "./button.ccss"
import { cardStyles } from "./card.ccss"

const app = document.querySelector<HTMLElement>("#app")!
app.className = cardStyles
app.innerHTML = "<h1>ccss</h1><p>Styled by .ccss files, typed in TypeScript.</p>"

const toggle = document.createElement("button")
toggle.className = buttonStyles({ intent: "primary" })
const label = () => {
  toggle.textContent = theme.current("palette") === "dark" ? "Light palette" : "Dark palette"
}
label()
toggle.onclick = async () => {
  const next = theme.current("palette") === "dark" ? "light" : "dark"
  await theme.apply("palette", next)
  label()
}

const danger = document.createElement("button")
danger.className = buttonStyles({ intent: "danger" })
danger.textContent = "Danger"

app.append(toggle, danger)
