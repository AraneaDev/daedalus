import { h } from 'vue'
import DefaultTheme from 'vitepress/theme-without-fonts'
import type { Theme } from 'vitepress'
import workbench from '../../screenshots/desktop-workbench.png'
import './style.css'

export default {
  extends: DefaultTheme,
  Layout: () =>
    h(DefaultTheme.Layout, null, {
      'home-hero-image': () =>
        h('figure', { class: 'workbench-preview' }, [
          h('img', {
            src: workbench,
            alt: 'Daedalus desktop showing an agent’s Git diff, service output, and a passing test run',
            width: 2560,
            height: 1440,
            fetchpriority: 'high',
          }),
          h('figcaption', [
            h('span', 'Desktop workbench'),
            h('a', { href: workbench, target: '_blank', rel: 'noopener' }, 'Open full-size screenshot'),
          ]),
        ]),
    }),
} satisfies Theme
