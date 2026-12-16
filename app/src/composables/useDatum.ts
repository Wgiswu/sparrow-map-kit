import { computed } from 'vue'
import { useMapStore } from '@/stores/map'
import { convertPoint } from '@/utils/area'

export function useDatum() {
  const mapStore = useMapStore()

  const displayDatum = computed(() => mapStore.displayDatum)

  const cursorBoth = computed(() => {
    const [lng, lat] = mapStore.cursorLngLat
    const d = displayDatum.value
    const wgs = convertPoint([lng, lat], d, 'WGS84')
    const gcj = convertPoint([lng, lat], d, 'GCJ02')
    return { wgs, gcj }
  })

  return { displayDatum, cursorBoth }
}
