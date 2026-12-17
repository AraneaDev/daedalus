import { h } from 'vue'
import DefaultTheme from 'vitepress/theme-without-fonts'
import type { Theme } from 'vitepress'
import ScreenshotGallery from './ScreenshotGallery.vue'
import workbench from '../../screenshots/desktop-workbench.png'
import './style.css'

export default {
  extends: DefaultTheme,
  Layout: () =>
    h(DefaultTheme.Layout, null, {
      'home-hero-image': () => h('button', {
        class: 'screenshot-trigger',
        type: 'button',
        'aria-haspopup': 'dialog',
      }, [h('img', {
        src: workbench,
        alt: 'Desktop workbench with a Git diff, service output and test results',
        width: 2560,
        height: 1440,
      })]),
      'layout-bottom': () => h(ScreenshotGallery),
    }),
} satisfies Theme
