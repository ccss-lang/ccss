<script setup lang="ts">
import { computed, onUnmounted, ref } from "vue"
import { theme } from "virtual:ccss-themes"
import { buttonStyles } from "./button.ccss"
import { cardStyles } from "./card.ccss"

const armed = ref(false)
const palette = ref(theme.current("palette"))
const next = computed(() => (palette.value === "dark" ? "light" : "dark"))
onUnmounted(theme.subscribe(() => (palette.value = theme.current("palette"))))
</script>

<template>
  <main :class="cardStyles">
    <h1>ccss and Vue</h1>
    <button :class="buttonStyles({ intent: 'primary' })" @click="theme.apply('palette', next)">
      Use the {{ next }} palette
    </button>
    <button :class="buttonStyles({ intent: armed ? 'danger' : 'primary' })" @click="armed = !armed">
      {{ armed ? "Danger" : "Safe" }}
    </button>
  </main>
</template>
