<script lang="ts">
	import './layout.css';
	import favicon from '#lib/assets/favicon.svg';
	import ToastHost from '../lib/components/ToastHost.svelte';
	import { theme } from '../lib/state/theme.svelte';
	import type { LayoutProps } from './$types';

	let { children }: LayoutProps = $props();

	$effect(() => {
		theme.init();
	});
</script>

<svelte:head>
	<link rel="icon" href={favicon} />
	<meta
		name="description"
		content="Mocksmith turns a SQL schema, a UI screenshot, or a public frontend repo into a live, stateful mock API."
	/>
</svelte:head>

{@render children()}
<ToastHost />
