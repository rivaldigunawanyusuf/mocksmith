<script lang="ts">
	import { page } from '$app/state';
	import {
		ArrowLeft,
		CircleX,
		CornerDownLeft,
		LoaderCircle,
		Search
	} from '@lucide/svelte';
	import { api } from '../../../lib/api/client';
	import DataTab from '../../../lib/components/DataTab.svelte';
	import EndpointsTab from '../../../lib/components/EndpointsTab.svelte';
	import FlowMap from '../../../lib/components/FlowMap.svelte';
	import InspectorTab from '../../../lib/components/InspectorTab.svelte';
	import PromptBar from '../../../lib/components/PromptBar.svelte';
	import ProTools from '../../../lib/components/ProTools.svelte';
	import TopBar from '../../../lib/components/TopBar.svelte';
	import { toasts } from '../../../lib/state/toast.svelte';
	import { WorkspaceState, type TabId } from '../../../lib/state/workspace.svelte';

	const tabs: { id: TabId; label: string }[] = [
		{ id: 'flow', label: 'Flow Map' },
		{ id: 'data', label: 'Data & Tables' },
		{ id: 'endpoints', label: 'API & Chaos' },
		{ id: 'inspector', label: 'Live Inspector' }
	];

	const exportFormats = [
		{ slug: 'openapi-json', label: 'OpenAPI 3.1 JSON' },
		{ slug: 'openapi-yaml', label: 'OpenAPI 3.1 YAML' },
		{ slug: 'sql', label: 'PostgreSQL DDL' },
		{ slug: 'prisma', label: 'Prisma schema' },
		{ slug: 'typescript', label: 'TypeScript types' }
	];

	let ws = $state.raw<WorkspaceState | null>(null);
	let activeTab = $state<TabId>('flow');
	let protoolsOpen = $state(false);
	let dataFocus = $state<string | null>(null);
	let endpointFocus = $state<string | null>(null);
	let resetSignal = $state(0);

	let paletteOpen = $state(false);
	let paletteQuery = $state('');
	let paletteIndex = $state(0);
	let paletteInput: HTMLInputElement | undefined = $state();

	$effect(() => {
		const id = page.params.id;
		if (!id) return;
		const instance = new WorkspaceState(id);
		ws = instance;
		activeTab = 'flow';
		protoolsOpen = false;
		void instance.load();
		return () => {
			instance.destroy();
		};
	});

	interface PaletteAction {
		id: string;
		label: string;
		hint?: string;
		run: () => void;
	}

	const paletteActions = $derived.by<PaletteAction[]>(() => {
		const actions: PaletteAction[] = [];
		tabs.forEach((tab, index) => {
			actions.push({
				id: `tab-${tab.id}`,
				label: `Go to ${tab.label}`,
				hint: String(index + 1),
				run: () => {
					activeTab = tab.id;
				}
			});
		});
		if (ws?.urls) {
			const urls = ws.urls;
			actions.push({
				id: 'copy-base',
				label: 'Copy Base URL',
				hint: 'C',
				run: () => void copyText(urls.base_url)
			});
			actions.push({
				id: 'copy-mcp',
				label: 'Copy MCP Sandbox URL',
				run: () => void copyText(urls.mcp_url)
			});
		}
		actions.push({
			id: 'protools',
			label: 'Open Pro Tools',
			run: () => {
				protoolsOpen = true;
			}
		});
		actions.push({
			id: 'reset',
			label: 'Reset sample data',
			hint: 'R',
			run: () => {
				resetSignal += 1;
			}
		});
		if (ws) {
			for (const format of exportFormats) {
				actions.push({
					id: `export-${format.slug}`,
					label: `Export ${format.label}`,
					run: () => {
						window.location.href = api.exportUrl(ws!.projectId, format.slug);
					}
				});
			}
		}
		return actions;
	});

	const filteredActions = $derived.by(() => {
		const needle = paletteQuery.trim().toLowerCase();
		return needle
			? paletteActions.filter((action) => action.label.toLowerCase().includes(needle))
			: paletteActions;
	});

	function openPalette(): void {
		paletteOpen = true;
		paletteQuery = '';
		paletteIndex = 0;
		queueMicrotask(() => paletteInput?.focus());
	}

	function closePalette(): void {
		paletteOpen = false;
	}

	function runAction(action: PaletteAction | undefined): void {
		if (!action) return;
		closePalette();
		action.run();
	}

	function onPaletteKeydown(event: KeyboardEvent): void {
		if (event.key === 'ArrowDown') {
			event.preventDefault();
			if (filteredActions.length > 0) paletteIndex = (paletteIndex + 1) % filteredActions.length;
		} else if (event.key === 'ArrowUp') {
			event.preventDefault();
			if (filteredActions.length > 0) {
				paletteIndex = (paletteIndex - 1 + filteredActions.length) % filteredActions.length;
			}
		} else if (event.key === 'Enter') {
			event.preventDefault();
			runAction(filteredActions[paletteIndex]);
		} else if (event.key === 'Escape') {
			event.preventDefault();
			closePalette();
		}
	}

	async function copyText(text: string): Promise<void> {
		try {
			await navigator.clipboard.writeText(text);
			toasts.push('Copied to clipboard', { tone: 'ok' });
		} catch {
			toasts.push('Could not copy to clipboard', { tone: 'err' });
		}
	}

	function isTypingTarget(target: EventTarget | null): boolean {
		const element = target as HTMLElement | null;
		return Boolean(
			element &&
				(element.tagName === 'INPUT' ||
					element.tagName === 'TEXTAREA' ||
					element.tagName === 'SELECT' ||
					element.isContentEditable)
		);
	}

	function onWindowKeydown(event: KeyboardEvent): void {
		if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k') {
			event.preventDefault();
			if (paletteOpen) closePalette();
			else openPalette();
			return;
		}
		if (paletteOpen) return;
		if (isTypingTarget(event.target) || event.metaKey || event.ctrlKey || event.altKey) return;
		if (event.key >= '1' && event.key <= '4') {
			activeTab = tabs[Number(event.key) - 1].id;
			return;
		}
		if ((event.key === 'c' || event.key === 'C') && ws?.urls) {
			void copyText(ws.urls.base_url);
		}
	}
</script>

<svelte:window onkeydown={onWindowKeydown} />

<svelte:head>
	<title>{ws?.project ? `${ws.project.name} · Mocksmith` : 'Workspace · Mocksmith'}</title>
</svelte:head>

{#snippet workspace(instance: WorkspaceState)}
	<div class="flex h-dvh flex-col overflow-hidden bg-canvas text-ink">
		{#if instance.loading}
			<div class="flex h-14 shrink-0 items-center gap-3 border-b border-line bg-surface px-4">
				<div class="h-7 w-7 animate-pulse rounded-md bg-elevated"></div>
				<div class="h-5 w-40 animate-pulse rounded-md bg-elevated"></div>
				<div class="ml-auto h-8 w-56 animate-pulse rounded-lg bg-elevated"></div>
			</div>
			<div class="flex flex-1 flex-col items-center justify-center gap-3">
				<LoaderCircle size={22} class="animate-spin text-ink-3" />
				<p class="text-[13px] text-ink-2">Loading your workspace…</p>
			</div>
		{:else if instance.error}
			<div class="flex flex-1 flex-col items-center justify-center gap-3 px-6 text-center">
				<CircleX size={26} class="text-err" />
				<h1 class="text-[20px] leading-7 font-medium">
					{instance.errorStatus === 404
						? 'This project was not found'
						: instance.errorStatus === 401
							? 'This project belongs to another browser'
							: 'Could not load this project'}
				</h1>
				<p class="max-w-md text-[13px] leading-5 text-ink-2">
					{#if instance.errorStatus === 404}
						It may have expired after 72 hours or been deleted. Create a new API from the Entry Hub.
					{:else if instance.errorStatus === 401}
						Projects are owned by the browser that created them through an HttpOnly cookie. Create a
						new API from the Entry Hub, or open this project in the browser that created it.
					{:else}
						{instance.error}
					{/if}
				</p>
				<div class="mt-1 flex items-center gap-2">
					{#if instance.errorStatus !== 404 && instance.errorStatus !== 401}
						<button
							type="button"
							class="inline-flex h-9 items-center gap-1.5 rounded-lg bg-primary px-3.5 text-[13px] font-medium text-on-primary hover:opacity-90"
							onclick={() => void instance.load()}
						>
							Try again
						</button>
					{/if}
					<a
						href="/"
						class="inline-flex h-9 items-center gap-1.5 rounded-lg border border-line px-3.5 text-[13px] text-ink-2 transition-colors hover:bg-elevated hover:text-ink"
					>
						<ArrowLeft size={14} /> Back to Entry Hub
					</a>
				</div>
			</div>
		{:else}
			<TopBar ws={instance} bind:protoolsOpen resetSignal={resetSignal} />

			<nav
				class="flex h-10 shrink-0 items-center gap-1 border-b border-line bg-surface px-3 sm:px-4"
				aria-label="Workspace tabs"
			>
				<div class="hidden h-full items-center gap-1 md:flex">
					{#each tabs as tab (tab.id)}
						<button
							type="button"
							class="relative h-full px-3 text-[13px] transition-colors {activeTab === tab.id
								? 'font-medium text-ink'
								: 'text-ink-2 hover:text-ink'}"
							onclick={() => (activeTab = tab.id)}
							aria-current={activeTab === tab.id ? 'page' : undefined}
						>
							{tab.label}
							{#if activeTab === tab.id}
								<span class="absolute inset-x-2 -bottom-px h-0.5 rounded-full bg-accent"></span>
							{/if}
						</button>
					{/each}
				</div>
				<label class="sr-only" for="mobile-tab">Workspace tab</label>
				<select
					id="mobile-tab"
					class="h-8 rounded-lg border border-line bg-canvas px-2 text-[13px] text-ink md:hidden"
					value={activeTab}
					onchange={(event) => (activeTab = event.currentTarget.value as TabId)}
				>
					{#each tabs as tab (tab.id)}
						<option value={tab.id}>{tab.label}</option>
					{/each}
				</select>
				<div class="ml-auto hidden items-center gap-2 font-mono text-[11px] text-ink-3 lg:flex">
					<span>1-4 tabs</span>
					<span aria-hidden="true">·</span>
					<span>C copy URL</span>
					<span aria-hidden="true">·</span>
					<span>R reset</span>
					<span aria-hidden="true">·</span>
					<span>Cmd+K actions</span>
				</div>
			</nav>

			<main class="relative min-h-0 flex-1 overflow-hidden pb-16">
				{#if activeTab === 'flow'}
					<FlowMap
						ws={instance}
						onopenendpoint={(id) => {
							endpointFocus = id;
							activeTab = 'endpoints';
						}}
						onopentable={(name) => {
							dataFocus = name;
							activeTab = 'data';
						}}
					/>
				{:else if activeTab === 'data'}
					<DataTab ws={instance} focusResource={dataFocus} />
				{:else if activeTab === 'endpoints'}
					<EndpointsTab ws={instance} focusEndpoint={endpointFocus} />
				{:else}
					<InspectorTab ws={instance} onopenendpoints={() => (activeTab = 'endpoints')} />
				{/if}
			</main>

			<PromptBar ws={instance} />
			<ProTools ws={instance} bind:open={protoolsOpen} />
		{/if}
	</div>
{/snippet}

{#if ws}
	{@render workspace(ws)}
{:else}
	<div class="flex h-dvh flex-col items-center justify-center gap-3 bg-canvas text-ink">
		<LoaderCircle size={22} class="animate-spin text-ink-3" />
		<p class="text-[13px] text-ink-2">Opening workspace…</p>
	</div>
{/if}

{#if paletteOpen}
	<div class="fixed inset-0 z-[60] flex items-start justify-center bg-black/40 px-4 pt-[12vh]" role="presentation">
		<button
			type="button"
			class="absolute inset-0 cursor-default"
			aria-label="Close command palette"
			tabindex="-1"
			onclick={closePalette}
		></button>
		<div
			class="relative w-[min(560px,100%)] overflow-hidden rounded-[14px] border border-line bg-surface shadow-2xl"
			role="dialog"
			aria-label="Command palette"
		>
			<div class="flex items-center gap-2 border-b border-line px-3.5">
				<Search size={15} class="shrink-0 text-ink-3" />
				<label class="sr-only" for="palette-input">Search actions</label>
				<input
					bind:this={paletteInput}
					id="palette-input"
					type="text"
					bind:value={paletteQuery}
					oninput={() => (paletteIndex = 0)}
					onkeydown={onPaletteKeydown}
					placeholder="Type a command…"
					class="h-11 min-w-0 flex-1 bg-transparent text-[13px] text-ink placeholder:text-ink-3 focus:outline-none"
					autocomplete="off"
				/>
				<kbd class="rounded-md border border-line bg-elevated px-1.5 py-0.5 font-mono text-[11px] text-ink-3">Esc</kbd>
			</div>
			<ul class="max-h-80 overflow-y-auto p-1.5" role="listbox" aria-label="Actions">
				{#each filteredActions as action, index (action.id)}
					<li role="option" aria-selected={index === paletteIndex}>
						<button
							type="button"
							class="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-[13px] transition-colors {index ===
							paletteIndex
								? 'bg-elevated text-ink'
								: 'text-ink-2 hover:bg-elevated hover:text-ink'}"
							onclick={() => runAction(action)}
							onmouseenter={() => (paletteIndex = index)}
						>
							<CornerDownLeft size={13} class="shrink-0 text-ink-3" />
							<span class="min-w-0 flex-1 truncate">{action.label}</span>
							{#if action.hint}
								<kbd class="rounded-md border border-line bg-canvas px-1.5 py-0.5 font-mono text-[11px] text-ink-3">{action.hint}</kbd>
							{/if}
						</button>
					</li>
				{/each}
				{#if filteredActions.length === 0}
					<li class="px-3 py-4 text-center text-[13px] text-ink-3">No matching actions</li>
				{/if}
			</ul>
		</div>
	</div>
{/if}
