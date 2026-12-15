<script setup lang="ts">
import { useRoute } from 'vitepress'
import { computed, nextTick, onMounted, onUnmounted, ref, shallowRef, watch } from 'vue'

interface Screenshot {
  button: HTMLButtonElement
  src: string
  alt: string
}

const route = useRoute()
const dialog = ref<HTMLDialogElement>()
const closeButton = ref<HTMLButtonElement>()
const screenshots = shallowRef<Screenshot[]>([])
const selected = ref(0)
const current = computed(() => screenshots.value[selected.value])
const hasPrevious = computed(() => selected.value > 0)
const hasNext = computed(() => selected.value < screenshots.value.length - 1)
let opener: HTMLButtonElement | undefined

function openScreenshot(event: MouseEvent) {
  const button = event.target instanceof Element
    ? event.target.closest<HTMLButtonElement>('button.screenshot-trigger')
    : null
  if (!button || !dialog.value || dialog.value.open) return

  const pageScreenshots = Array.from(document.querySelectorAll<HTMLButtonElement>(
    '.vp-doc button.screenshot-trigger',
  )).flatMap((trigger) => {
    const image = trigger.querySelector('img')
    if (!image || !trigger.getClientRects().length) return []
    return [{ button: trigger, src: image.src, alt: image.alt }]
  })
  const index = pageScreenshots.findIndex((screenshot) => screenshot.button === button)
  if (index < 0) return
  opener = button
  screenshots.value = pageScreenshots
  zoomed.value = false
  selected.value = index
  dialog.value.showModal()
  closeButton.value?.focus({ preventScroll: true })
}

const zoomed = ref(false)
const stage = ref<HTMLDivElement>()

async function toggleZoom(event: MouseEvent) {
  const box = stage.value
  if (!box) return
  const rect = box.getBoundingClientRect()
  const x = event.detail ? (event.clientX - rect.left) / rect.width : 0.5
  const y = event.detail ? (event.clientY - rect.top) / rect.height : 0.5
  zoomed.value = !zoomed.value
  await nextTick()
  box.scrollTo(x * box.scrollWidth - box.clientWidth / 2, y * box.scrollHeight - box.clientHeight / 2)
}

function move(step: -1 | 1) {
  const index = selected.value + step
  if (index < 0 || index >= screenshots.value.length) return
  const focusedStep = (document.activeElement as HTMLElement | null)?.dataset.screenshotStep
  if ((index === 0 && focusedStep === 'previous') ||
      (index === screenshots.value.length - 1 && focusedStep === 'next')) {
    closeButton.value?.focus({ preventScroll: true })
  }
  zoomed.value = false
  selected.value = index
}

function navigate(event: KeyboardEvent) {
  if (zoomed.value && stage.value?.contains(document.activeElement)) return
  if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return
  event.preventDefault()
  move(event.key === 'ArrowLeft' ? -1 : 1)
}

function clearGallery() {
  const button = opener
  opener = undefined
  screenshots.value = []
  if (button?.isConnected) button.focus({ preventScroll: true })
}

watch(() => route.path, () => {
  opener = undefined
  dialog.value?.close()
})
onMounted(() => document.addEventListener('click', openScreenshot))
onUnmounted(() => document.removeEventListener('click', openScreenshot))
</script>

<template>
  <dialog
    ref="dialog"
    class="screenshot-gallery"
    aria-label="Screenshot viewer"
    @click.self="dialog?.close()"
    @close="clearGallery"
    @keydown.stop="navigate"
  >
    <div class="screenshot-gallery-content">
      <div class="screenshot-gallery-toolbar">
        <button ref="closeButton" type="button" @click="dialog?.close()">Close</button>
      </div>
      <figure v-if="current" class="screenshot-gallery-figure">
        <div ref="stage" class="screenshot-stage">
          <button type="button" aria-label="Show original size" :aria-pressed="zoomed" @click="toggleZoom">
            <img :src="current.src" :alt="current.alt">
          </button>
        </div>
        <figcaption aria-live="polite">{{ current.alt }}</figcaption>
      </figure>
      <nav v-if="screenshots.length > 1" class="screenshot-gallery-nav" aria-label="Screenshots on this page">
        <button v-if="hasPrevious" type="button" data-screenshot-step="previous" @click="move(-1)">Previous</button>
        <span>{{ selected + 1 }} of {{ screenshots.length }}</span>
        <button v-if="hasNext" type="button" data-screenshot-step="next" @click="move(1)">Next</button>
      </nav>
    </div>
  </dialog>
</template>

<style>
.screenshot-trigger {
  display: block;
  max-width: 100%;
  cursor: zoom-in;
  border-radius: 6px;
}

.screenshot-trigger:focus-visible {
  outline: 2px solid var(--vp-c-brand-1);
  outline-offset: 3px;
}

html:has(.screenshot-gallery[open]) {
  overflow: hidden;
}

.screenshot-gallery {
  width: min(94vw, 1600px);
  max-width: none;
  max-height: 94dvh;
  padding: 0;
  overflow: auto;
  overscroll-behavior: contain;
  color: var(--daedalus-ink);
  color-scheme: dark;
  background: var(--daedalus-chrome);
  border: 1px solid var(--daedalus-edge);
  border-radius: 8px;
}

.screenshot-gallery::backdrop {
  background: #08090bd9;
}

.screenshot-gallery-content {
  display: grid;
  gap: 8px;
  padding: clamp(8px, 2vw, 18px);
}

.screenshot-gallery-toolbar {
  display: flex;
  justify-content: flex-end;
}

.screenshot-gallery-figure {
  min-width: 0;
  display: grid;
  justify-items: center;
  gap: 8px;
  margin: 0;
}

.screenshot-gallery-figure img {
  display: block;
  max-width: 100%;
  max-height: max(45dvh, calc(94dvh - 10rem));
  object-fit: contain;
}

.screenshot-gallery-figure figcaption {
  max-width: 76ch;
  color: var(--daedalus-muted);
  font-size: 0.875rem;
  text-align: center;
}

.screenshot-gallery-nav {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr);
  align-items: center;
  gap: 8px;
}

.screenshot-gallery-nav span {
  grid-column: 2;
  color: var(--daedalus-muted);
  font: 0.875rem var(--vp-font-family-mono);
}

.screenshot-gallery-nav [data-screenshot-step='previous'] {
  grid-column: 1;
  justify-self: start;
}

.screenshot-gallery-nav [data-screenshot-step='next'] {
  grid-column: 3;
  justify-self: end;
}

.screenshot-gallery button {
  min-height: 44px;
  padding: 0 0.75rem;
  color: var(--daedalus-ink);
  background: var(--daedalus-raised);
  border: 1px solid var(--daedalus-edge);
  border-radius: 5px;
  cursor: pointer;
}

.screenshot-gallery button:hover {
  border-color: var(--daedalus-mint);
}

.screenshot-gallery button:focus-visible {
  outline: 2px solid var(--daedalus-mint);
  outline-offset: 2px;
}

.screenshot-stage {
  max-width: 100%;
  max-height: max(45dvh, calc(94dvh - 10rem));
  overflow: auto;
}

.screenshot-stage button {
  display: block;
  padding: 0;
  border: none;
  cursor: zoom-in;
}

.screenshot-stage button:focus-visible { outline-offset: -3px; }
.screenshot-stage button[aria-pressed="true"] { cursor: zoom-out; }
.screenshot-stage button[aria-pressed="true"] img {
  max-width: none;
  max-height: none;
}
</style>
