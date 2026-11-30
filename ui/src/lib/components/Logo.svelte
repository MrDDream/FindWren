<script lang="ts">
  // Logo retenu : la loupe au nid avec son œuf doré.
  let { size = 20 }: { size?: number } = $props();
  const small = $derived(size < 40);
</script>

<svg width={size} height={size} viewBox="0 0 64 64" aria-hidden="true" style="flex: none">
  <rect width="64" height="64" rx="16" fill="#2F5BEA" />
  <circle cx="28" cy="28" r="15" fill="none" stroke="#FFFFFF" stroke-width={small ? 5.5 : 5} />
  <path d="M39 39l11 11" stroke="#FFFFFF" stroke-width={small ? 7 : 6.5} stroke-linecap="round" />
  <path d="M19.5 29.5q8.5 9 17 0" fill="none" stroke="#FFFFFF" stroke-width={small ? 3.8 : 3.2} stroke-linecap="round" />
  <ellipse cx="28" cy="25.5" rx={small ? 4.8 : 4.2} ry={small ? 5.8 : 5.2} fill="#FFC85C" />
</svg>
