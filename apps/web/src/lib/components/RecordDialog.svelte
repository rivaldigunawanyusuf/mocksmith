<script lang="ts">
	import { X } from '@lucide/svelte';
	import { ApiError } from '../api/client';
	import type { Field, Resource } from '../api/types';
	import { errorMessage, parseFieldInput, valueToInput } from '../utils/format';

	interface Props {
		open: boolean;
		mode: 'create' | 'edit';
		resource: Resource;
		initial?: Record<string, unknown> | null;
		onsubmit: (data: Record<string, unknown>) => Promise<void>;
		onclose: () => void;
	}
	let { open, mode, resource, initial = null, onsubmit, onclose }: Props = $props();

	let dialog: HTMLDialogElement | undefined = $state();
	let values = $state<Record<string, string>>({});
	let fieldErrors = $state<Record<string, string>>({});
	let formError = $state<string | null>(null);
	let busy = $state(false);

	const fields = $derived(resource.fields.filter((field) => mode === 'create' ? !field.read_only : true));

	$effect(() => {
		if (!dialog) return;
		if (open && !dialog.open) {
			const next: Record<string, string> = {};
			for (const field of resource.fields) {
				if (mode === 'edit' && initial) {
					next[field.name] = valueToInput(initial[field.name]);
				} else {
					next[field.name] = '';
				}
			}
			values = next;
			fieldErrors = {};
			formError = null;
			dialog.showModal();
		} else if (!open && dialog.open) {
			dialog.close();
		}
	});

	function inputType(field: Field): string {
		switch (field.type) {
			case 'integer':
			case 'number':
				return 'number';
			default:
				return 'text';
		}
	}

	function placeholder(field: Field): string {
		switch (field.type) {
			case 'json':
				return '{"key": "value"}';
			case 'datetime':
				return '2026-10-01T10:00:00Z';
			case 'date':
				return '2026-10-01';
			case 'email':
				return 'name@example.com';
			case 'url':
				return 'https://example.com';
			default:
				return '';
		}
	}

	async function submit(): Promise<void> {
		if (busy) return;
		const errors: Record<string, string> = {};
		const payload: Record<string, unknown> = {};
		for (const field of fields) {
			if (field.read_only) continue;
			// number inputs coerce their binding to a number, so normalize back to text
			const raw = valueToInput(values[field.name] ?? '');
			const unchanged =
				mode === 'edit' && initial && raw === valueToInput(initial[field.name]);
			if (unchanged) continue;
			if (mode === 'create' && raw.trim() === '' && !field.required && field.default === undefined) {
				if (field.references) {
					errors[field.name] = 'is required';
					continue;
				}
				if (field.nullable) {
					payload[field.name] = null;
					continue;
				}
				continue;
			}
			const parsed = parseFieldInput(field, raw);
			if (!parsed.ok) {
				errors[field.name] = parsed.message;
			} else {
				payload[field.name] = parsed.value;
			}
		}
		if (Object.keys(errors).length > 0) {
			fieldErrors = errors;
			return;
		}
		busy = true;
		formError = null;
		try {
			await onsubmit(payload);
			busy = false;
			onclose();
		} catch (err) {
			busy = false;
			if (err instanceof ApiError) {
				const mapped: Record<string, string> = {};
				for (const item of err.errors) {
					if (item.field) mapped[item.field] = item.message;
				}
				fieldErrors = mapped;
				formError = err.detail;
			} else {
				formError = errorMessage(err);
			}
		}
	}

	function handleCancel(event: Event): void {
		event.preventDefault();
		if (!busy) onclose();
	}
</script>

<dialog
	bind:this={dialog}
	oncancel={handleCancel}
	class="m-auto max-h-[min(720px,calc(100vh-48px))] w-[min(560px,calc(100vw-32px))] rounded-[14px] border border-line bg-surface p-0 text-ink backdrop:bg-black/50"
	aria-label={mode === 'create' ? `New ${resource.label} record` : `Edit ${resource.label} record`}
>
	{#if open}
		<div class="flex max-h-[inherit] flex-col">
			<div class="flex items-center justify-between border-b border-line px-5 py-3.5">
				<h2 class="text-[16px] leading-6 font-medium">
					{mode === 'create' ? `New ${resource.label} record` : `Edit ${resource.label} record`}
				</h2>
				<button
					type="button"
					class="inline-flex h-7 w-7 items-center justify-center rounded-lg text-ink-3 transition-colors hover:bg-elevated hover:text-ink"
					onclick={() => !busy && onclose()}
					aria-label="Close dialog"
				>
					<X size={16} />
				</button>
			</div>

			<form
				class="flex min-h-0 flex-1 flex-col"
				onsubmit={(event) => {
					event.preventDefault();
					void submit();
				}}
			>
				<div class="min-h-0 flex-1 space-y-3.5 overflow-y-auto px-5 py-4">
					{#if formError}
						<p class="rounded-lg border border-err/40 bg-err-tint px-3 py-2 text-[12px] text-err" role="alert">
							{formError}
						</p>
					{/if}
					{#each fields as field (field.name)}
						<div>
							<label class="flex items-baseline justify-between gap-2 text-[12px] font-medium text-ink-2" for={`field-${field.name}`}>
								<span class="font-mono text-ink">{field.name}</span>
								<span class="font-normal text-ink-3">
									{field.type}{field.required ? ' · required' : ''}{field.read_only ? ' · read-only' : ''}
								</span>
							</label>
							{#if field.description}
								<p class="mt-0.5 text-[12px] text-ink-3">{field.description}</p>
							{/if}
							{#if field.type === 'enum'}
								<select
									id={`field-${field.name}`}
									class="mt-1 h-9 w-full rounded-lg border border-line bg-canvas px-2.5 text-[13px] text-ink disabled:opacity-60"
									bind:value={values[field.name]}
									disabled={field.read_only}
								>
									<option value="">{field.nullable || !field.required ? 'Not set' : 'Choose a value'}</option>
									{#each field.enum_values ?? [] as option (option)}
										<option value={option}>{option}</option>
									{/each}
								</select>
							{:else if field.type === 'boolean'}
								<select
									id={`field-${field.name}`}
									class="mt-1 h-9 w-full rounded-lg border border-line bg-canvas px-2.5 text-[13px] text-ink disabled:opacity-60"
									bind:value={values[field.name]}
									disabled={field.read_only}
								>
									<option value="">Not set</option>
									<option value="true">true</option>
									<option value="false">false</option>
								</select>
							{:else if field.type === 'json' || field.type === 'text'}
								<textarea
									id={`field-${field.name}`}
									rows="3"
									class="mt-1 w-full rounded-lg border border-line bg-canvas px-2.5 py-2 font-mono text-[12px] text-ink placeholder:text-ink-3 disabled:opacity-60"
									placeholder={placeholder(field)}
									bind:value={values[field.name]}
									disabled={field.read_only}
								></textarea>
							{:else}
								<input
									id={`field-${field.name}`}
									type={inputType(field)}
									step={field.type === 'number' ? 'any' : undefined}
									class="mt-1 h-9 w-full rounded-lg border border-line bg-canvas px-2.5 text-[13px] text-ink placeholder:text-ink-3 disabled:opacity-60"
									placeholder={placeholder(field)}
									bind:value={values[field.name]}
									disabled={field.read_only}
								/>
							{/if}
							{#if fieldErrors[field.name]}
								<p class="mt-1 text-[12px] text-err" role="alert">{fieldErrors[field.name]}</p>
							{/if}
						</div>
					{/each}
				</div>
				<div class="flex justify-end gap-2 border-t border-line px-5 py-3.5">
					<button
						type="button"
						class="h-9 rounded-lg border border-line px-3 text-[13px] transition-colors hover:bg-elevated disabled:opacity-50"
						onclick={onclose}
						disabled={busy}
					>
						Cancel
					</button>
					<button
						type="submit"
						class="h-9 rounded-lg bg-primary px-3.5 text-[13px] font-medium text-on-primary transition-opacity hover:opacity-90 disabled:opacity-50"
						disabled={busy}
					>
						{busy ? 'Saving…' : mode === 'create' ? 'Create record' : 'Save changes'}
					</button>
				</div>
			</form>
		</div>
	{/if}
</dialog>
