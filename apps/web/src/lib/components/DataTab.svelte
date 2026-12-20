<script lang="ts">
	import {
		ArrowDown,
		ArrowUp,
		Database,
		Pencil,
		Plus,
		Search,
		Trash,
		X
	} from '@lucide/svelte';
	import { ApiError, api } from '../api/client';
	import type { Field, ListMeta, Resource } from '../api/types';
	import type { WorkspaceState } from '../state/workspace.svelte';
	import { toasts } from '../state/toast.svelte';
	import { errorMessage, fieldTypeLabel, keyOf } from '../utils/format';
	import ConfirmDialog from './ConfirmDialog.svelte';
	import DataCell from './DataCell.svelte';
	import RecordDialog from './RecordDialog.svelte';

	interface Props {
		ws: WorkspaceState;
		focusResource?: string | null;
	}
	let { ws, focusResource = null }: Props = $props();

	let selectedResource = $state('');
	let rows = $state.raw<Record<string, unknown>[]>([]);
	let meta = $state.raw<ListMeta>({ page: 1, limit: 20, total: 0, total_pages: 0 });
	let counts = $state.raw<Record<string, number>>({});
	let loading = $state(true);
	let error = $state<string | null>(null);
	let searchInput = $state('');
	let search = $state('');
	let sort = $state('');
	let page = $state(1);
	const limit = 20;
	let filterField = $state<string | null>(null);
	let filterValue = $state<string | null>(null);
	let reloadToken = 0;

	let dialogMode = $state<'create' | 'edit' | null>(null);
	let dialogRecord = $state<Record<string, unknown> | null>(null);
	let pendingDelete = $state<{ key: string } | null>(null);
	let deleting = $state(false);

	const blueprint = $derived(ws.blueprint);
	const resources = $derived(blueprint?.resources ?? []);
	const resource: Resource | undefined = $derived(
		resources.find((item) => item.name === selectedResource)
	);
	const visibleFields = $derived(resource?.fields ?? []);

	$effect(() => {
		if (!selectedResource && resources.length > 0) selectResource(resources[0].name);
	});

	$effect(() => {
		if (focusResource && resources.some((item) => item.name === focusResource)) {
			if (focusResource !== selectedResource) selectResource(focusResource);
		}
	});

	$effect(() => {
		const value = searchInput;
		const timer = window.setTimeout(() => {
			search = value.trim();
			page = 1;
		}, 250);
		return () => window.clearTimeout(timer);
	});

	// Counts per table, refreshed when data changes anywhere in the workspace.
	$effect(() => {
		const revision = ws.dataRevision;
		const list = resources;
		if (list.length === 0) return;
		let cancelled = false;
		void revision;
		(async () => {
			const entries = await Promise.all(
				list.map(async (item) => {
					try {
						const result = await api.listData(ws.projectId, item.name, { limit: 1 });
						return [item.name, result.meta.total] as const;
					} catch {
						return [item.name, item.seed.length] as const;
					}
				})
			);
			if (!cancelled) counts = Object.fromEntries(entries);
		})();
		return () => {
			cancelled = true;
		};
	});

	$effect(() => {
		const name = selectedResource;
		const pageValue = page;
		const searchValue = search;
		const sortValue = sort;
		const revision = ws.dataRevision;
		const fKey = filterField;
		const fValue = filterValue;
		void revision;
		if (!name) return;
		const token = ++reloadToken;
		loading = true;
		error = null;
		const params: Record<string, string | number | undefined> = {
			page: pageValue,
			limit,
			search: searchValue || undefined,
			sort: sortValue || undefined
		};
		if (fKey && fValue !== null) params[fKey] = fValue;
		api
			.listData(ws.projectId, name, params)
			.then((result) => {
				if (token !== reloadToken) return;
				rows = result.data;
				meta = result.meta;
				loading = false;
			})
			.catch((err) => {
				if (token !== reloadToken) return;
				error = errorMessage(err);
				loading = false;
			});
	});

	function selectResource(name: string): void {
		selectedResource = name;
		page = 1;
		searchInput = '';
		search = '';
		sort = '';
		filterField = null;
		filterValue = null;
		rows = [];
		loading = true;
	}

	function toggleSort(field: Field): void {
		if (sort === field.name) sort = `-${field.name}`;
		else if (sort === `-${field.name}`) sort = '';
		else sort = field.name;
		page = 1;
	}

	async function saveCell(
		row: Record<string, unknown>,
		field: Field,
		value: unknown
	): Promise<string | null> {
		if (!resource) return 'No table selected';
		try {
			await api.updateData(ws.projectId, resource.name, keyOf(resource, row), {
				[field.name]: value
			});
			ws.dataRevision += 1;
			return null;
		} catch (err) {
			return err instanceof ApiError ? err.errors[0]?.message ?? err.detail : errorMessage(err);
		}
	}

	function followRelation(field: Field, value: unknown): void {
		if (!field.references || value === null || value === undefined) return;
		filterField = field.references.field;
		filterValue = String(value);
		page = 1;
		if (field.references.resource !== selectedResource) {
			selectResource(field.references.resource);
			filterField = field.references.field;
			filterValue = String(value);
		}
	}

	function openCreate(): void {
		dialogRecord = null;
		dialogMode = 'create';
	}

	function openEdit(row: Record<string, unknown>): void {
		dialogRecord = row;
		dialogMode = 'edit';
	}

	async function submitDialog(data: Record<string, unknown>): Promise<void> {
		if (!resource) return;
		if (dialogMode === 'create') {
			await api.createData(ws.projectId, resource.name, data);
			toasts.push(`Created a ${resource.label} record`, { tone: 'ok' });
		} else if (dialogMode === 'edit' && dialogRecord) {
			await api.updateData(ws.projectId, resource.name, keyOf(resource, dialogRecord), data);
			toasts.push('Record saved', { tone: 'ok' });
		}
		ws.dataRevision += 1;
	}

	async function confirmDelete(): Promise<void> {
		if (!pendingDelete || !resource) return;
		deleting = true;
		try {
			await api.deleteData(ws.projectId, resource.name, pendingDelete.key);
			toasts.push('Record deleted', { tone: 'ok' });
			pendingDelete = null;
			ws.dataRevision += 1;
		} catch (err) {
			toasts.push(`Could not delete: ${errorMessage(err)}`, { tone: 'err' });
		} finally {
			deleting = false;
		}
	}

	const rangeStart = $derived(meta.total === 0 ? 0 : (meta.page - 1) * meta.limit + 1);
	const rangeEnd = $derived(Math.min(meta.total, meta.page * meta.limit));
</script>

<div class="flex h-full min-h-0">
	<!-- Table list -->
	<aside class="flex w-[200px] shrink-0 flex-col border-r border-line bg-surface max-md:hidden">
		<div class="border-b border-line px-3 py-2.5 text-[12px] font-medium text-ink-3">
			Tables
		</div>
		<ul class="flex-1 overflow-y-auto p-1.5">
			{#each resources as item (item.name)}
				<li>
					<button
						type="button"
						class="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-[13px] transition-colors {item.name ===
						selectedResource
							? 'bg-elevated text-ink'
							: 'text-ink-2 hover:bg-elevated hover:text-ink'}"
						onclick={() => selectResource(item.name)}
						aria-current={item.name === selectedResource}
					>
						<Database size={14} class="shrink-0 text-ink-3" />
						<span class="min-w-0 flex-1 truncate font-mono text-[12px]">{item.name}</span>
						<span class="font-mono text-[11px] tabular-nums text-ink-3"
							>{counts[item.name] ?? item.seed.length}</span
						>
					</button>
				</li>
			{/each}
		</ul>
	</aside>

	<!-- Records -->
	<section class="flex min-w-0 flex-1 flex-col">
		{#if resources.length > 0}
			<div class="flex flex-wrap items-center gap-2 border-b border-line bg-surface px-4 py-2.5">
				<label class="sr-only" for="data-table-select">Table</label>
				<select
					id="data-table-select"
					class="h-8 rounded-lg border border-line bg-canvas px-2 font-mono text-[12px] text-ink md:hidden"
					value={selectedResource}
					onchange={(event) => selectResource(event.currentTarget.value)}
				>
					{#each resources as item (item.name)}
						<option value={item.name}>{item.name}</option>
					{/each}
				</select>

				<div class="relative">
					<Search size={14} class="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-ink-3" />
					<label class="sr-only" for="data-search">Search records</label>
					<input
						id="data-search"
						type="search"
						bind:value={searchInput}
						placeholder="Search records…"
						class="h-8 w-56 rounded-lg border border-line bg-canvas pr-2.5 pl-8 text-[13px] text-ink placeholder:text-ink-3"
					/>
				</div>

				{#if filterField && filterValue !== null}
					<button
						type="button"
						class="inline-flex h-7 items-center gap-1.5 rounded-[4px] bg-info-tint px-2 font-mono text-[12px] text-info"
						onclick={() => {
							filterField = null;
							filterValue = null;
							page = 1;
						}}
						title="Clear filter"
					>
						{filterField} = {filterValue}
						<X size={12} />
					</button>
				{/if}

				<div class="ml-auto flex items-center gap-2">
					<span class="hidden text-[12px] text-ink-3 sm:inline">
						Edits here bypass chaos and are tagged as workspace traffic.
					</span>
					<button
						type="button"
						class="inline-flex h-8 items-center gap-1.5 rounded-lg bg-primary px-3 text-[13px] font-medium text-on-primary transition-opacity hover:opacity-90"
						onclick={openCreate}
					>
						<Plus size={14} /> New record
					</button>
				</div>
			</div>

			<div class="min-h-0 flex-1 overflow-auto">
				{#if error}
					<div class="m-6 rounded-xl border border-err/40 bg-err-tint px-4 py-3 text-[13px] text-err" role="alert">
						<p class="font-medium">Could not load records: {error}</p>
						<button
							type="button"
							class="mt-1.5 text-[13px] font-medium underline underline-offset-2"
							onclick={() => (ws.dataRevision += 1)}
						>
							Try again
						</button>
					</div>
				{:else if loading && rows.length === 0}
					<div class="p-4">
						{#each [0, 1, 2, 3, 4, 5] as row (row)}
							<div class="mb-2 h-9 animate-pulse rounded-lg bg-elevated"></div>
						{/each}
					</div>
				{:else if rows.length === 0}
					<div class="flex h-full flex-col items-center justify-center gap-2 px-6 py-16 text-center">
						<Database size={22} class="text-ink-3" />
						<p class="text-[14px] font-medium">No records yet</p>
						<p class="max-w-sm text-[13px] text-ink-2">
							{search || filterField
								? 'No records match the current search or filter. Clear it to see everything.'
								: `Create the first ${resource?.label ?? ''} record, or reset the sample data to restore the seed rows.`}
						</p>
						{#if search || filterField}
							<button
								type="button"
								class="mt-1 text-[13px] font-medium text-accent hover:underline"
								onclick={() => {
									searchInput = '';
									search = '';
									filterField = null;
									filterValue = null;
								}}
							>
								Clear search and filters
							</button>
						{:else}
							<button
								type="button"
								class="mt-1 inline-flex h-8 items-center gap-1.5 rounded-lg bg-primary px-3 text-[13px] font-medium text-on-primary hover:opacity-90"
								onclick={openCreate}
							>
								<Plus size={14} /> New record
							</button>
						{/if}
					</div>
				{:else if resource}
					<table class="w-full min-w-max border-collapse text-left">
						<thead class="sticky top-0 z-[1] bg-surface">
							<tr class="border-b border-line">
								{#each visibleFields as field (field.name)}
									<th class="px-3 py-2 align-bottom">
										<button
											type="button"
											class="flex items-center gap-1.5 font-mono text-[12px] font-medium text-ink hover:text-accent"
											onclick={() => toggleSort(field)}
											title={`Sort by ${field.name}`}
										>
											{field.name}
											{#if sort === field.name}
												<ArrowUp size={12} class="text-accent" />
											{:else if sort === `-${field.name}`}
												<ArrowDown size={12} class="text-accent" />
											{/if}
										</button>
										<p class="mt-0.5 text-[11px] font-normal text-ink-3">
											{fieldTypeLabel(field)}{#if field.references} · links {field.references.resource}{/if}{#if field.read_only} · read-only{/if}
										</p>
									</th>
								{/each}
								<th class="w-[76px] px-3 py-2 text-right text-[11px] font-normal text-ink-3">Actions</th>
							</tr>
						</thead>
						<tbody>
							{#each rows as row (keyOf(resource, row))}
								<tr class="h-9 border-b border-line/70 transition-colors hover:bg-elevated/60">
									{#each visibleFields as field (field.name)}
										<DataCell
											{field}
											value={row[field.name]}
											onsave={(value) => saveCell(row, field, value)}
											onfollow={followRelation}
										/>
									{/each}
									<td class="px-3 py-1 text-right">
										<div class="inline-flex items-center gap-0.5">
											<button
												type="button"
												class="inline-flex h-7 w-7 items-center justify-center rounded-md text-ink-3 transition-colors hover:bg-elevated hover:text-ink"
												onclick={() => openEdit(row)}
												title="Edit record"
												aria-label={`Edit record ${keyOf(resource, row)}`}
											>
												<Pencil size={14} />
											</button>
											<button
												type="button"
												class="inline-flex h-7 w-7 items-center justify-center rounded-md text-ink-3 transition-colors hover:bg-err-tint hover:text-err"
												onclick={() => (pendingDelete = { key: keyOf(resource, row) })}
												title="Delete record"
												aria-label={`Delete record ${keyOf(resource, row)}`}
											>
												<Trash size={14} />
											</button>
										</div>
									</td>
								</tr>
							{/each}
						</tbody>
					</table>
				{/if}
			</div>

			<div class="flex items-center justify-between border-t border-line bg-surface px-4 py-2 text-[12px] text-ink-2">
				<span class="font-mono tabular-nums">
					{#if meta.total === 0}
						0 records
					{:else}
						{rangeStart} to {rangeEnd} of {meta.total}
					{/if}
				</span>
				<div class="flex items-center gap-1.5">
					<button
						type="button"
						class="h-7 rounded-lg border border-line px-2.5 transition-colors hover:bg-elevated disabled:opacity-40"
						disabled={page <= 1 || loading}
						onclick={() => (page = Math.max(1, page - 1))}
					>
						Previous
					</button>
					<span class="font-mono tabular-nums text-ink-3">
						{meta.page} / {Math.max(1, meta.total_pages)}
					</span>
					<button
						type="button"
						class="h-7 rounded-lg border border-line px-2.5 transition-colors hover:bg-elevated disabled:opacity-40"
						disabled={page >= meta.total_pages || loading}
						onclick={() => (page = page + 1)}
					>
						Next
					</button>
				</div>
			</div>
		{:else}
			<div class="flex h-full items-center justify-center p-10 text-[13px] text-ink-2">
				This API has no tables yet.
			</div>
		{/if}
	</section>
</div>

{#if resource}
	<RecordDialog
		open={dialogMode !== null}
		mode={dialogMode ?? 'create'}
		{resource}
		initial={dialogRecord}
		onsubmit={submitDialog}
		onclose={() => {
			dialogMode = null;
			dialogRecord = null;
		}}
	/>
	<ConfirmDialog
		open={pendingDelete !== null}
		title={`Delete ${resource.label} record?`}
		description={`Record ${pendingDelete?.key ?? ''} will be removed from ${resource.name}. Records that reference it will block the delete. This cannot be undone.`}
		confirmLabel="Delete record"
		danger
		busy={deleting}
		onconfirm={() => void confirmDelete()}
		onclose={() => {
			if (!deleting) pendingDelete = null;
		}}
	/>
{/if}
