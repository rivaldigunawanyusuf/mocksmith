<script lang="ts">
	import { Check, LoaderCircle, RotateCcw, Sparkles, X } from '@lucide/svelte';
	import { ApiError } from '../api/client';
	import type { RevisionOutcome } from '../api/types';
	import type { WorkspaceState } from '../state/workspace.svelte';
	import { errorMessage } from '../utils/format';

	interface Props {
		ws: WorkspaceState;
	}
	let { ws }: Props = $props();

	let prompt = $state('');
	let submitting = $state(false);
	let error = $state<string | null>(null);
	let hint = $state<string | null>(null);
	let outcome = $state<RevisionOutcome | null>(null);
	let undoing = $state(false);
	let inputEl: HTMLInputElement | undefined = $state();

	const nextVersion = $derived((ws.project?.current_version ?? 0) + 1);

	async function submit(): Promise<void> {
		const text = prompt.trim();
		if (!text || submitting) return;
		submitting = true;
		error = null;
		hint = null;
		outcome = null;
		try {
			const result = await ws.revise(text);
			outcome = result;
			prompt = '';
		} catch (err) {
			if (err instanceof ApiError) {
				if (err.code === 'ai_disabled') {
					error = 'AI revisions are disabled because FIREWORKS_API_KEY is not configured.';
					hint = 'Add the key to .env and restart the server. Rollback, chaos, and data editing keep working.';
				} else {
					error = err.detail;
					if (err.errors.length > 0) {
						hint = err.errors
							.slice(0, 3)
							.map((item) => `${item.field || 'output'}: ${item.message}`)
							.join(' · ');
					} else if (err.hint) {
						hint = err.hint;
					}
				}
			} else {
				error = errorMessage(err);
			}
		} finally {
			submitting = false;
		}
	}

	async function undo(): Promise<void> {
		if (!outcome || undoing) return;
		undoing = true;
		await ws.rollback(outcome.version - 1);
		undoing = false;
		outcome = null;
	}

	function onkeydown(event: KeyboardEvent): void {
		if (event.key === 'Enter' && !event.shiftKey) {
			event.preventDefault();
			void submit();
		}
	}

	function onWindowKeydown(event: KeyboardEvent): void {
		if (event.key !== '/' || event.metaKey || event.ctrlKey || event.altKey) return;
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
		event.preventDefault();
		inputEl?.focus();
	}
</script>

<svelte:window onkeydown={onWindowKeydown} />

<div class="pointer-events-none fixed inset-x-0 bottom-4 z-30 flex flex-col items-center gap-2 px-3">
	{#if outcome}
		<div
			class="pointer-events-auto flex w-[min(640px,100%)] items-start gap-2.5 rounded-xl border border-line bg-surface px-3.5 py-2.5 text-[13px] shadow-lg"
			role="status"
		>
			<Check size={15} class="mt-0.5 shrink-0 text-ok" />
			<div class="min-w-0 flex-1">
				<p class="font-medium">v{outcome.version} created</p>
				<p class="text-[12px] leading-5 text-ink-2">{outcome.summary}</p>
			</div>
			<button
				type="button"
				class="inline-flex h-7 shrink-0 items-center gap-1.5 rounded-lg border border-line px-2 text-[12px] text-ink-2 transition-colors hover:bg-elevated hover:text-ink disabled:opacity-50"
				onclick={() => void undo()}
				disabled={undoing}
			>
				<RotateCcw size={12} /> {undoing ? 'Undoing…' : `Undo (rollback to v${outcome.version - 1})`}
			</button>
			<button
				type="button"
				class="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-lg text-ink-3 hover:bg-elevated hover:text-ink"
				onclick={() => (outcome = null)}
				aria-label="Dismiss change summary"
			>
				<X size={14} />
			</button>
		</div>
	{/if}

	{#if error}
		<div
			class="pointer-events-auto flex w-[min(640px,100%)] items-start gap-2 rounded-xl border border-err/40 bg-err-tint px-3.5 py-2.5 text-[12px] leading-5 text-err shadow-lg"
			role="alert"
		>
			<div class="min-w-0 flex-1">
				<p class="font-medium">{error}</p>
				{#if hint}
					<p class="text-ink-2">{hint}</p>
				{/if}
			</div>
			<button
				type="button"
				class="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-md hover:bg-err/10"
				onclick={() => {
					error = null;
					hint = null;
				}}
				aria-label="Dismiss error"
			>
				<X size={13} />
			</button>
		</div>
	{/if}

	<div
		class="pointer-events-auto flex w-[min(640px,100%)] items-center gap-2 rounded-[14px] border border-line bg-surface py-2 pr-2 pl-3.5 shadow-lg"
	>
		{#if submitting}
			<LoaderCircle size={16} class="shrink-0 animate-spin text-ink-3" />
		{:else}
			<Sparkles size={16} class="shrink-0 text-inferred" />
		{/if}
		<label for="prompt-bar-input" class="sr-only">Describe a change to the API</label>
		<input
			bind:this={inputEl}
			id="prompt-bar-input"
			type="text"
			bind:value={prompt}
			onkeydown={onkeydown}
			disabled={submitting}
			placeholder="Describe a change, for example: add loyalty_points to customers"
			class="h-9 min-w-0 flex-1 bg-transparent text-[13px] text-ink placeholder:text-ink-3 focus:outline-none disabled:opacity-60"
		/>
		<span class="hidden shrink-0 font-mono text-[11px] text-ink-3 sm:inline">
			creates v{nextVersion} · records kept
		</span>
		<kbd
			class="hidden h-6 shrink-0 items-center rounded-md border border-line bg-elevated px-1.5 font-mono text-[11px] text-ink-3 lg:inline-flex"
			title="Press / to focus the prompt bar"
			>/</kbd
		>
		<button
			type="button"
			class="inline-flex h-9 shrink-0 items-center gap-1.5 rounded-lg bg-primary px-3.5 text-[13px] font-medium text-on-primary transition-opacity hover:opacity-90 active:scale-[0.98] disabled:opacity-40"
			onclick={() => void submit()}
			disabled={submitting || !prompt.trim()}
			aria-busy={submitting}
		>
			{submitting ? 'Updating…' : 'Apply change'}
		</button>
	</div>
</div>
