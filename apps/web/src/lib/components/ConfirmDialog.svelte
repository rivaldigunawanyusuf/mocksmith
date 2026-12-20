<script lang="ts">
	import { X } from '@lucide/svelte';

	interface Props {
		open: boolean;
		title: string;
		description: string;
		confirmLabel: string;
		cancelLabel?: string;
		danger?: boolean;
		busy?: boolean;
		onconfirm: () => void;
		onclose: () => void;
	}
	let {
		open,
		title,
		description,
		confirmLabel,
		cancelLabel = 'Cancel',
		danger = false,
		busy = false,
		onconfirm,
		onclose
	}: Props = $props();

	let dialog: HTMLDialogElement | undefined = $state();
	let cancelButton: HTMLButtonElement | undefined = $state();

	$effect(() => {
		if (!dialog) return;
		if (open && !dialog.open) {
			dialog.showModal();
			queueMicrotask(() => cancelButton?.focus());
		} else if (!open && dialog.open) {
			dialog.close();
		}
	});

	function handleCancel(event: Event): void {
		event.preventDefault();
		if (!busy) onclose();
	}
</script>

<dialog
	bind:this={dialog}
	oncancel={handleCancel}
	class="m-auto w-[min(440px,calc(100vw-32px))] rounded-[14px] border border-line bg-surface p-0 text-ink backdrop:bg-black/50"
	aria-label={title}
>
	{#if open}
		<div class="p-5">
			<div class="flex items-start justify-between gap-4">
				<h2 class="text-[16px] leading-6 font-medium">{title}</h2>
				<button
					type="button"
					class="inline-flex h-7 w-7 items-center justify-center rounded-lg text-ink-3 transition-colors hover:bg-elevated hover:text-ink"
					onclick={() => !busy && onclose()}
					aria-label="Close dialog"
				>
					<X size={16} />
				</button>
			</div>
			<p class="mt-2 text-[13px] leading-5 whitespace-pre-line text-ink-2">{description}</p>
			<div class="mt-5 flex justify-end gap-2">
				<button
					bind:this={cancelButton}
					type="button"
					class="h-9 rounded-lg border border-line px-3 text-[13px] transition-colors hover:bg-elevated disabled:opacity-50"
					onclick={onclose}
					disabled={busy}
				>
					{cancelLabel}
				</button>
				<button
					type="button"
					class="h-9 rounded-lg px-3 text-[13px] font-medium transition-opacity disabled:opacity-50 {danger
						? 'bg-err text-canvas hover:opacity-90'
						: 'bg-primary text-on-primary hover:opacity-90'}"
					onclick={onconfirm}
					disabled={busy}
				>
					{busy ? 'Working…' : confirmLabel}
				</button>
			</div>
		</div>
	{/if}
</dialog>
