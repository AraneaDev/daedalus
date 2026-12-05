import { h } from 'vue'
import DefaultTheme from 'vitepress/theme-without-fonts'
import type { Theme } from 'vitepress'
import workbench from '../../screenshots/desktop-workbench.png'
import ScreenshotGallery from './ScreenshotGallery.vue'
import './style.css'

export default {
  extends: DefaultTheme,
  Layout: () =>
    h(DefaultTheme.Layout, null, {
      'layout-bottom': () => h(ScreenshotGallery),
      'home-hero-image': () =>
        h('figure', { class: 'workbench-preview' }, [
          h('button', { type: 'button', class: 'screenshot-trigger', 'aria-haspopup': 'dialog' }, [
            h('img', {
              src: workbench,
              alt: 'Daedalus desktop showing an agent’s Git diff, service output, and a passing test run',
              width: 2560,
              height: 1440,
              fetchpriority: 'high',
            }),
          ]),
          h('figcaption', 'Desktop workbench'),
        ]),
    }),
} satisfies Theme
