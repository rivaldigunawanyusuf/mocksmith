<script lang="ts">
	import type { Field } from '../api/types';
	import { parseFieldInput, valueToInput } from '../utils/format';

	interface Props {
		field: Field;
		value: unknown;
		onsave: (value: unknown) => Promise<string | null>;
		onfollow: (field: Field, value: unknown) => void;
	}
	let { field, value, onsave, onfollow }: Props = $props();

	const editable = $derived(!field.read_only && field.type !== 'json');
	let editing = $state(false);
	let draft = $state('');
	let error = $state<string | null>(null);
	let saving = $state(false);
	let inputEl: HTMLInputElement | HTMLSelectElement | undefined = $state();

	function start(): void {
		if (!editable) return;
		editing = true;
		draft = valueToInput(value);
		error = null;
		queueMicrotask(() => inputEl?.focus());
	}

	async function commit(): Promise<void> {
		if (!editing || saving) return;
		const parsed = parseFieldInput(field, draft);
		if (!parsed.ok) {
			error = parsed.message;
			return;
		}
		if (parsed.value === value && typeof value !== 'object') {
			editing = false;
			return;
		}
		saving = true;
		const failure = await onsave(parsed.value);
		saving = false;
		if (failure) {
			error = failure;
		} else {
			editing = false;
			error = null;
		}
	}

	function cancel(): void {
		if (saving) return;
		editing = false;
		error = null;
	}

	function onkeydown(event: KeyboardEvent): void {
		if (event.key === 'Enter') {
			event.preventDefault();
			void commit();
		} else if (event.key === 'Escape') {
			event.preventDefault();
			cancel();
		}
	}

	function cellText(item: unknown): string {
		if (item === null || item === undefined) return 'null';
		if (typeof item === 'object') return JSON.stringify(item);
		return String(item);
	}
</script>

<td class="px-3 py-1 text-[13px] whitespace-nowrap">
	{#if editing}
		<div class="relative">
			{#if field.type === 'enum' || field.type === 'boolean'}
				<select
					bind:this={inputEl}
					class="h-7 rounded-md border border-accent bg-canvas px-1.5 font-mono text-[12px] text-ink"
					bind:value={draft}
					onkeydown={onkeydown}
					onblur={() => void commit()}
					disabled={saving}
					aria-label={`Edit ${field.name}`}
				>
					<option value="">{field.nullable ? 'null' : 'Choose'}</option>
					{#each field.type === 'enum' ? (field.enum_values ?? []) : ['true', 'false'] as option (option)}
						<option value={option}>{option}</option>
					{/each}
				</select>
			{:else}
				<input
					bind:this={inputEl}
					class="h-7 w-full min-w-[96px] rounded-md border border-accent bg-canvas px-1.5 font-mono text-[12px] text-ink"
					bind:value={draft}
					onkeydown={onkeydown}
					onblur={() => void commit()}
					disabled={saving}
					aria-label={`Edit ${field.name}`}
				/>
			{/if}
			{#if error}
				<p
					class="absolute top-full left-0 z-10 mt-0.5 rounded bg-err-tint px-1.5 py-0.5 text-[11px] whitespace-nowrap text-err"
					role="alert"
				>
					{error}
				</p>
			{/if}
		</div>
	{:else if field.references && value !== null && value !== undefined}
		<button
			type="button"
			class="inline-flex h-6 items-center gap-1 rounded-[4px] bg-elevated px-2 font-mono text-[12px] text-ink-2 transition-colors hover:bg-info-tint hover:text-info"
			onclick={() => onfollow(field, value)}
			title={`Open ${field.references.resource} record ${cellText(value)}`}
		>
			{field.references.resource} #{cellText(value)}
		</button>
	{:else if editable}
		<button
			type="button"
			class="block w-full cursor-text rounded px-1 py-0.5 text-left hover:bg-elevated {typeof value ===
			'number'
				? 'font-mono tabular-nums'
				: ''} {value === null || value === undefined ? 'text-ink-3' : ''}"
			onclick={start}
			title="Click to edit"
		>
			{cellText(value)}
		</button>
	{:else}
		<span
			class="{typeof value === 'number' ? 'font-mono tabular-nums' : ''} {value === null ||
			value === undefined
				? 'text-ink-3'
				: ''}"
		>
			{cellText(value)}
		</span>
	{/if}
</td>
