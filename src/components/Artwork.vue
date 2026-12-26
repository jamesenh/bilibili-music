<script setup lang="ts">
/** 仅展示原稿中的插画区域。所有文字、控件、徽标与交互由组件独立绘制。 */
import { computed } from 'vue'

const props = defineProps<{ name: string }>()

/** 图集内的插画边界，采用原始像素坐标，按容器大小等比裁切。 */
const art: Record<string, string> = {
  dusk: '573 80 990 292',
  sea: '285 455 239 230',
  stage: '549 455 230 230',
  train: '804 455 229 230',
  jazz: '1060 455 228 230',
  loft: '1316 455 245 230',
  clouds: '26 379 50 49',
  moon: '26 447 50 49',
  show: '26 516 50 49',
  hills: '26 584 50 49',
  tree: '28 884 92 88',
  avatar: '1204 12 46 46',
}
const sheet = new URL('../assets/blue-hour.png', import.meta.url).href
const frame = computed(() => art[props.name] ?? art.tree)
</script>

<template>
  <svg class="artwork" :viewBox="frame" preserveAspectRatio="none" aria-hidden="true" focusable="false">
    <image :href="sheet" width="1586" height="992" />
  </svg>
</template>

<style scoped>
.artwork { display:block; width:100%; height:100%; overflow:hidden; pointer-events:none; }
</style>
