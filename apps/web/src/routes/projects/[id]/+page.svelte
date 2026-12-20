<script lang="ts">
	import { page } from '$app/state';
	import { ArrowLeft, CircleX, LoaderCircle } from '@lucide/svelte';
	import FlowMap from '../../../lib/components/FlowMap.svelte';
	import TopBar from '../../../lib/components/TopBar.svelte';
	import { WorkspaceState } from '../../../lib/state/workspace.svelte';

	let ws = $state.raw<WorkspaceState | null>(null);
	let protoolsOpen = $state(false);

	$effect(() => {
		const id = page.params.id;
		if (!id) return;
		const instance = new WorkspaceState(id);
		ws = instance;
		void instance.load();
		return () => {
			instance.destroy();
		};
	});
</script>

<svelte:head>
	<title>{ws?.project ? `${ws.project.name} · Mocksmith` : 'Workspace · Mocksmith'}</title>
</svelte:head>

{#if ws}
	{#if ws.loading}
		<div class="flex h-dvh flex-col items-center justify-center gap-3 bg-canvas text-ink">
			<LoaderCircle size={22} class="animate-spin text-ink-3" />
			<p class="text-[13px] text-ink-2">Loading your workspace…</p>
		</div>
	{:else if ws.error}
		<div class="flex h-dvh flex-col items-center justify-center gap-3 bg-canvas px-6 text-center text-ink">
			<CircleX size={26} class="text-err" />
			<h1 class="text-[20px] leading-7 font-medium">
				{ws.errorStatus === 404
					? 'This project was not found'
					: ws.errorStatus === 401
						? 'This project belongs to another browser'
						: 'Could not load this project'}
			</h1>
			<p class="max-w-md text-[13px] leading-5 text-ink-2">
				{ws.errorStatus === 404
					? 'It may have expired after 72 hours or been deleted. Create a new API from the Entry Hub.'
					: ws.errorStatus === 401
						? 'Projects are owned by the browser that created them through an HttpOnly cookie. Create a new API from the Entry Hub, or open this project in the browser that created it.'
						: ws.error}
			</p>
			<a
				href="/"
				class="inline-flex h-9 items-center gap-1.5 rounded-lg border border-line px-3.5 text-[13px] text-ink-2 transition-colors hover:bg-elevated hover:text-ink"
			>
				<ArrowLeft size={14} /> Back to Entry Hub
			</a>
		</div>
	{:else}
		<div class="flex h-dvh flex-col overflow-hidden bg-canvas text-ink">
			<TopBar ws={ws} bind:protoolsOpen />
			<main class="relative min-h-0 flex-1 overflow-hidden">
				<FlowMap ws={ws} onopenendpoint={() => {}} onopentable={() => {}} />
			</main>
		</div>
	{/if}
{:else}
	<div class="flex h-dvh items-center justify-center bg-canvas text-ink">
		<LoaderCircle size={22} class="animate-spin text-ink-3" />
	</div>
{/if}
