<script lang="ts">
	import {
		Check,
		ChevronDown,
		Download,
		Pencil,
		RotateCcw,
		Wrench
	} from '@lucide/svelte';
	import { api } from '../api/client';
	import type { WorkspaceState } from '../state/workspace.svelte';
	import { shortUrl, timeAgo } from '../utils/format';
	import ConfirmDialog from './ConfirmDialog.svelte';
	import CopyButton from './CopyButton.svelte';
	import ThemeToggle from './ThemeToggle.svelte';

	interface Props {
		ws: WorkspaceState;
		protoolsOpen?: boolean;
		resetSignal?: number;
	}
	let { ws, protoolsOpen = $bindable(false), resetSignal = 0 }: Props = $props();

	let editingName = $state(false);
	let nameDraft = $state('');
	let nameInput: HTMLInputElement | undefined = $state();
	let versionsOpen = $state(false);
	let exportOpen = $state(false);
	let resetOpen = $state(false);
	let resetting = $state(false);

	const project = $derived(ws.project);
	const baseUrl = $derived(ws.urls?.base_url ?? '');
	const mcpUrl = $derived(ws.urls?.mcp_url ?? '');
	const currentVersion = $derived(project?.current_version ?? 1);
	const currentSummary = $derived(
		ws.versions.find((version) => version.version === currentVersion) ?? null
	);

	const exportFormats = [
		{ slug: 'openapi-json', label: 'OpenAPI 3.1 JSON', ext: '.json' },
		{ slug: 'openapi-yaml', label: 'OpenAPI 3.1 YAML', ext: '.yaml' },
		{ slug: 'sql', label: 'PostgreSQL DDL', ext: '.sql' },
		{ slug: 'prisma', label: 'Prisma schema', ext: '.prisma' },
		{ slug: 'typescript', label: 'TypeScript types', ext: '.ts' }
	];

	function startRename(): void {
		if (!project) return;
		nameDraft = project.name;
		editingName = true;
		queueMicrotask(() => nameInput?.select());
	}

	async function saveRename(): Promise<void> {
		if (!editingName) return;
		editingName = false;
		await ws.rename(nameDraft);
	}

	function cancelRename(): void {
		editingName = false;
	}

	function onNameKeydown(event: KeyboardEvent): void {
		if (event.key === 'Enter') {
			event.preventDefault();
			void saveRename();
		} else if (event.key === 'Escape') {
			event.preventDefault();
			cancelRename();
		}
	}

	async function rollbackTo(version: number): Promise<void> {
		versionsOpen = false;
		await ws.rollback(version);
	}

	async function confirmReset(): Promise<void> {
		resetting = true;
		await ws.resetSeed();
		resetting = false;
		resetOpen = false;
	}

	$effect(() => {
		if (resetSignal > 0) resetOpen = true;
	});

	function onWindowKeydown(event: KeyboardEvent): void {
		if (event.key !== 'r' && event.key !== 'R') return;
		if (event.metaKey || event.ctrlKey || event.altKey) return;
		const target = event.target as HTMLElement | null;
		if (
			target &&
			(target.tagName === 'INPUT' ||
				target.tagName === 'TEXTAREA' ||
				target.tagName === 'SELECT' ||
				target.isContentEditable)
		) {
			return;
		}
		if (resetOpen) return;
		event.preventDefault();
		resetOpen = true;
	}
</script>

<svelte:window onkeydown={onWindowKeydown} />

<header class="flex min-h-14 shrink-0 flex-wrap items-center gap-x-3 gap-y-2 border-b border-line bg-surface px-3 py-2 sm:px-4">
	<div class="flex min-w-0 items-center gap-2.5">
		<a
			href="/"
			class="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-md bg-primary text-[12px] font-semibold text-on-primary"
			title="Back to Entry Hub"
			aria-label="Mocksmith home"
		>
			M
		</a>
		{#if project}
			{#if editingName}
				<input
					bind:this={nameInput}
					bind:value={nameDraft}
					onkeydown={onNameKeydown}
					onblur={() => void saveRename()}
					maxlength="80"
					aria-label="Project name"
					class="h-8 w-48 rounded-lg border border-accent bg-canvas px-2 text-[14px] font-medium text-ink focus:outline-none sm:w-60"
				/>
			{:else}
				<button
					type="button"
					class="group inline-flex min-w-0 items-center gap-1.5 rounded-lg px-1.5 py-1 text-left transition-colors hover:bg-elevated"
					onclick={startRename}
					title="Rename project"
				>
					<span class="max-w-[180px] truncate text-[14px] leading-5 font-medium sm:max-w-[240px]">
						{project.name}
					</span>
					<Pencil size={12} class="shrink-0 text-ink-3 opacity-0 transition-opacity group-hover:opacity-100" />
				</button>
			{/if}
		{/if}

		<!-- Version selector -->
		<div class="relative">
			<button
				type="button"
				class="inline-flex h-8 items-center gap-1.5 rounded-lg border border-line px-2.5 font-mono text-[12px] text-ink-2 transition-colors hover:bg-elevated hover:text-ink"
				onclick={() => {
					versionsOpen = !versionsOpen;
					exportOpen = false;
				}}
				aria-haspopup="menu"
				aria-expanded={versionsOpen}
				title="Version history"
			>
				v{currentVersion}
				{#if currentSummary}
					<span class="hidden text-ink-3 sm:inline">· {timeAgo(currentSummary.created_at)}</span>
				{/if}
				<ChevronDown size={13} />
			</button>
			{#if versionsOpen}
				<button
					type="button"
					class="fixed inset-0 z-10 cursor-default"
					aria-label="Close version menu"
					tabindex="-1"
					onclick={() => (versionsOpen = false)}
				></button>
				<div
					class="absolute top-9 left-0 z-20 w-[320px] max-w-[calc(100vw-24px)] rounded-xl border border-line bg-surface p-1.5 shadow-lg"
					role="menu"
				>
					<p class="px-2.5 py-1.5 text-[11px] font-medium tracking-wide text-ink-3 uppercase">
						Versions
					</p>
					{#each ws.versions as version (version.version)}
						<div class="flex items-start justify-between gap-2 rounded-lg px-2.5 py-2 hover:bg-elevated">
							<div class="min-w-0">
								<p class="font-mono text-[12px] text-ink">
									v{version.version}
									<span class="text-ink-3">
										· {version.created_by.replace('_', ' ')} · {timeAgo(version.created_at)}
									</span>
								</p>
								<p class="truncate text-[12px] text-ink-2" title={version.change_summary}>
									{version.change_summary || 'No summary'}
								</p>
							</div>
							{#if version.version === currentVersion}
								<span class="inline-flex shrink-0 items-center gap-1 rounded-[4px] bg-ok-tint px-1.5 py-0.5 text-[10px] font-medium text-ok">
									<Check size={10} /> current
								</span>
							{:else}
								<button
									type="button"
									class="inline-flex h-7 shrink-0 items-center gap-1 rounded-lg border border-line px-2 text-[11px] text-ink-2 transition-colors hover:bg-surface hover:text-ink"
									onclick={() => void rollbackTo(version.version)}
								>
									<RotateCcw size={11} /> Rollback to this
								</button>
							{/if}
						</div>
					{/each}
				</div>
			{/if}
		</div>
	</div>

	<!-- URL fields -->
	<div class="order-last flex min-w-0 flex-1 flex-wrap items-center gap-2 lg:order-none lg:justify-center">
		<div
			class="flex h-8 min-w-0 items-center gap-1 rounded-lg border border-line bg-canvas pr-1 pl-2.5"
			title={baseUrl}
		>
			<span class="shrink-0 text-[11px] font-medium text-ink-3">Base URL</span>
			<span class="hidden truncate font-mono text-[12px] text-ink-2 sm:inline">{shortUrl(baseUrl, 44)}</span>
			<CopyButton text={baseUrl} title="Copy Base URL" class="h-6! border-0! px-1.5!" />
		</div>
		<div
			class="flex h-8 min-w-0 items-center gap-1 rounded-lg border border-line bg-canvas pr-1 pl-2.5"
			title={mcpUrl}
		>
			<span class="shrink-0 text-[11px] font-medium text-ink-3">MCP URL</span>
			<span class="hidden truncate font-mono text-[12px] text-ink-2 md:inline">{shortUrl(mcpUrl, 36)}</span>
			<CopyButton text={mcpUrl} title="Copy MCP Sandbox URL" class="h-6! border-0! px-1.5!" />
		</div>
	</div>

	<!-- Right actions -->
	<div class="ml-auto flex items-center gap-1.5">
		<button
			type="button"
			class="inline-flex h-8 items-center gap-1.5 rounded-lg border border-line px-2.5 text-[12px] text-ink-2 transition-colors hover:bg-elevated hover:text-ink"
			onclick={() => (resetOpen = true)}
			title="Reset sample data"
		>
			<RotateCcw size={13} />
			<span class="hidden xl:inline">Reset seed</span>
		</button>

		<div class="relative">
			<button
				type="button"
				class="inline-flex h-8 items-center gap-1.5 rounded-lg border border-line px-2.5 text-[12px] text-ink-2 transition-colors hover:bg-elevated hover:text-ink"
				onclick={() => {
					exportOpen = !exportOpen;
					versionsOpen = false;
				}}
				aria-haspopup="menu"
				aria-expanded={exportOpen}
				title="Export handoff files"
			>
				<Download size={13} />
				<span class="hidden xl:inline">Export</span>
				<ChevronDown size={12} />
			</button>
			{#if exportOpen}
				<button
					type="button"
					class="fixed inset-0 z-10 cursor-default"
					aria-label="Close export menu"
					tabindex="-1"
					onclick={() => (exportOpen = false)}
				></button>
				<div
					class="absolute top-9 right-0 z-20 w-[230px] rounded-xl border border-line bg-surface p-1.5 shadow-lg"
					role="menu"
				>
					<p class="px-2.5 py-1.5 text-[11px] font-medium tracking-wide text-ink-3 uppercase">
						Export handoff
					</p>
					{#each exportFormats as format (format.slug)}
						<a
							href={api.exportUrl(ws.projectId, format.slug)}
							download
							class="flex items-center justify-between rounded-lg px-2.5 py-2 text-[13px] text-ink-2 transition-colors hover:bg-elevated hover:text-ink"
							role="menuitem"
							onclick={() => (exportOpen = false)}
						>
							{format.label}
							<span class="font-mono text-[11px] text-ink-3">{format.ext}</span>
						</a>
					{/each}
				</div>
			{/if}
		</div>

		<button
			type="button"
			class="inline-flex h-8 items-center gap-1.5 rounded-lg border px-2.5 text-[12px] font-medium transition-colors {protoolsOpen
				? 'border-accent bg-info-tint text-info'
				: 'border-line text-ink-2 hover:bg-elevated hover:text-ink'}"
			onclick={() => (protoolsOpen = !protoolsOpen)}
			aria-pressed={protoolsOpen}
			title="Pro Tools: verify, MCP, audit, versions"
		>
			<Wrench size={13} />
			<span class="hidden sm:inline">Pro Tools</span>
		</button>

		<ThemeToggle />
	</div>
</header>

<ConfirmDialog
	open={resetOpen}
	title="Reset sample data?"
	description={`Every table is replaced with the seed rows from the current version (v${currentVersion}). Records you created or edited will be removed. Chaos rules and request logs are kept.`}
	confirmLabel="Reset sample data"
	danger
	busy={resetting}
	onconfirm={() => void confirmReset()}
	onclose={() => {
		if (!resetting) resetOpen = false;
	}}
/>
