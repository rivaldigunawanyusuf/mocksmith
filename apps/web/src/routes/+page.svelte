<script lang="ts">
	import {
		ArrowRight,
		CalendarDays,
		Database,
		FileText,
		GitBranch,
		Image as ImageIcon,
		LoaderCircle,
		ReceiptText,
		ShoppingBag,
		Sparkles,
		Upload,
		X
	} from '@lucide/svelte';
	import { goto } from '$app/navigation';
	import { ApiError, api } from '../lib/api/client';
	import type { CreatedProject, PresetSummary } from '../lib/api/types';
	import ThemeToggle from '../lib/components/ThemeToggle.svelte';
	import { errorMessage } from '../lib/utils/format';

	type InputKind = 'sql' | 'prisma' | 'openapi' | 'notes' | 'github' | 'image';
	type ModeChoice = 'auto' | Exclude<InputKind, 'image'>;

	const MAX_IMAGE_BYTES = 5 * 1024 * 1024;

	const kindLabels: Record<InputKind, string> = {
		sql: 'PostgreSQL DDL',
		prisma: 'Prisma schema',
		openapi: 'OpenAPI JSON',
		notes: 'Product notes',
		github: 'GitHub repo',
		image: 'Image'
	};

	const presetIcons: Record<string, typeof ShoppingBag> = {
		ecommerce: ShoppingBag,
		pos: ReceiptText,
		booking: CalendarDays
	};

	let presets = $state.raw<PresetSummary[]>([]);
	let presetCards = $derived(
		presets.map((preset) => ({ ...preset, Icon: presetIcons[preset.slug] ?? Database }))
	);
	let presetsLoading = $state(true);
	let presetsError = $state<string | null>(null);

	let text = $state('');
	let mode = $state<ModeChoice>('auto');
	let file = $state<File | null>(null);
	let fileError = $state<string | null>(null);
	let dragging = $state(false);
	let aiEnrich = $state(false);
	let submitting = $state(false);
	let progress = $state('');
	let error = $state<string | null>(null);
	let errorHint = $state<string | null>(null);
	let creatingSlug = $state<string | null>(null);
	let fileInput: HTMLInputElement | undefined = $state();
	let dragDepth = 0;

	const detected = $derived(detectKind(text));
	const effectiveKind = $derived<InputKind | null>(
		file ? 'image' : mode === 'auto' ? detected : mode
	);
	const canSubmit = $derived.by(() => {
		if (submitting || creatingSlug) return false;
		if (file) return true;
		if (!text.trim()) return false;
		if (effectiveKind === 'github') return /^https:\/\/github\.com\/[A-Za-z0-9-]+\/[A-Za-z0-9._-]+/.test(text.trim());
		return effectiveKind !== null;
	});
	const supportsEnrich = $derived(
		effectiveKind === 'sql' || effectiveKind === 'prisma' || effectiveKind === 'openapi'
	);
	const buttonLabel = $derived(
		submitting ? 'Generating…' : effectiveKind === 'image' ? 'Analyze screenshot' : 'Generate backend'
	);

	$effect(() => {
		let cancelled = false;
		api
			.getPresets()
			.then((result) => {
				if (cancelled) return;
				presets = result.presets;
				presetsLoading = false;
			})
			.catch((err) => {
				if (cancelled) return;
				presetsLoading = false;
				presetsError = errorMessage(err);
			});
		return () => {
			cancelled = true;
		};
	});

	let previewUrl = $state<string | null>(null);

	$effect(() => {
		return () => {
			if (previewUrl) URL.revokeObjectURL(previewUrl);
		};
	});

	function detectKind(value: string): InputKind | null {
		const trimmed = value.trim();
		if (!trimmed) return null;
		if (/^(https?:\/\/)?(www\.)?github\.com\/[^/\s]+\/[^/\s]+/.test(trimmed)) return 'github';
		if (/create\s+(table|type)\b/i.test(trimmed)) return 'sql';
		if (/(^|\n)\s*(model|enum)\s+\w+\s*\{/.test(trimmed) || /@id\b/.test(trimmed) || /generator\s+client\s*\{/.test(trimmed) || /datasource\s+db\s*\{/.test(trimmed)) return 'prisma';
		if (trimmed.startsWith('{')) {
			try {
				const parsed = JSON.parse(trimmed) as Record<string, unknown>;
				if (parsed && typeof parsed === 'object' && 'openapi' in parsed) return 'openapi';
			} catch {
				// Not JSON; fall through to notes.
			}
		}
		return 'notes';
	}

	function acceptFile(candidate: File | undefined | null): void {
		fileError = null;
		if (!candidate) return;
		const allowed = ['image/png', 'image/jpeg', 'image/webp'];
		if (!allowed.includes(candidate.type)) {
			fileError = 'Use a PNG, JPEG, or WebP screenshot.';
			return;
		}
		if (candidate.size > MAX_IMAGE_BYTES) {
			fileError = 'Screenshots must be 5 MB or smaller.';
			return;
		}
		if (previewUrl) URL.revokeObjectURL(previewUrl);
		file = candidate;
		previewUrl = URL.createObjectURL(candidate);
	}

	function clearFile(): void {
		if (previewUrl) URL.revokeObjectURL(previewUrl);
		previewUrl = null;
		file = null;
		fileError = null;
		if (fileInput) fileInput.value = '';
	}

	function onPaste(event: ClipboardEvent): void {
		const files = event.clipboardData?.files;
		if (files && files.length > 0 && files[0].type.startsWith('image/')) {
			event.preventDefault();
			acceptFile(files[0]);
		}
	}

	function onDragEnter(event: DragEvent): void {
		event.preventDefault();
		dragDepth += 1;
		dragging = true;
	}

	function onDragOver(event: DragEvent): void {
		event.preventDefault();
		if (event.dataTransfer) event.dataTransfer.dropEffect = 'copy';
	}

	function onDragLeave(event: DragEvent): void {
		event.preventDefault();
		dragDepth = Math.max(0, dragDepth - 1);
		if (dragDepth === 0) dragging = false;
	}

	function onDrop(event: DragEvent): void {
		event.preventDefault();
		dragDepth = 0;
		dragging = false;
		const dropped = event.dataTransfer?.files?.[0];
		acceptFile(dropped);
	}

	async function generate(): Promise<void> {
		if (!canSubmit) return;
		submitting = true;
		error = null;
		errorHint = null;
		progress =
			effectiveKind === 'image'
				? 'Reading the screenshot with the vision model…'
				: effectiveKind === 'notes'
					? 'Designing your API with AI…'
					: effectiveKind === 'github'
						? 'Fetching and scanning the repository…'
						: aiEnrich
							? 'Parsing the schema, then enriching with AI…'
							: 'Parsing the schema…';
		try {
			let created: CreatedProject;
			if (effectiveKind === 'image' && file) {
				created = await api.createFromImage(file);
			} else if (effectiveKind === 'github') {
				const url = text.trim().startsWith('http') ? text.trim() : `https://${text.trim()}`;
				created = await api.createFromSource({ kind: 'github_repo', url, ai_enrich: aiEnrich });
			} else {
				created = await api.createFromSource({
					kind: effectiveKind ?? 'notes',
					text,
					...(supportsEnrich ? { ai_enrich: aiEnrich } : {})
				});
			}
			await goto(`/projects/${created.project.id}`);
		} catch (err) {
			submitting = false;
			progress = '';
			if (err instanceof ApiError) {
				error = err.detail;
				if (err.code === 'ai_disabled') {
					errorHint =
						'Screenshots, notes, and AI enrichment need FIREWORKS_API_KEY in .env. Presets, SQL, Prisma, OpenAPI, and GitHub imports work without it.';
				} else if (err.errors.length > 0) {
					errorHint = err.errors
						.slice(0, 4)
						.map((item) => `${item.field || 'input'}: ${item.message}`)
						.join(' · ');
				} else if (err.hint) {
					errorHint = err.hint;
				}
			} else {
				error = errorMessage(err);
			}
		}
	}

	async function launchPreset(slug: string): Promise<void> {
		if (creatingSlug) return;
		creatingSlug = slug;
		error = null;
		errorHint = null;
		try {
			const created = await api.createFromPreset(slug);
			await goto(`/projects/${created.project.id}`);
		} catch (err) {
			creatingSlug = null;
			error = errorMessage(err);
		}
	}

	function onComposerKeydown(event: KeyboardEvent): void {
		if ((event.metaKey || event.ctrlKey) && event.key === 'Enter') {
			event.preventDefault();
			void generate();
		}
	}
</script>

<svelte:head>
	<title>Mocksmith · Your backend, before your backend exists</title>
</svelte:head>

<div class="flex min-h-screen flex-col bg-canvas text-ink">
	<header class="flex h-14 items-center justify-between px-5 sm:px-8">
		<a href="/" class="flex items-center gap-2 text-[15px] font-semibold tracking-tight">
			<span
				class="inline-flex h-6 w-6 items-center justify-center rounded-md bg-primary text-[12px] font-semibold text-on-primary"
				aria-hidden="true">M</span
			>
			Mocksmith
		</a>
		<ThemeToggle />
	</header>

	<main class="mx-auto flex w-full max-w-[780px] flex-1 flex-col px-5 pt-10 pb-16 sm:px-8 sm:pt-16">
		<div class="text-center">
			<h1 class="text-[28px] leading-9 font-medium tracking-[-0.02em] sm:text-[32px] sm:leading-10">
				Your backend, before your backend exists.
			</h1>
			<p class="mx-auto mt-3 max-w-[560px] text-[14px] leading-6 text-ink-2">
				Paste SQL, Prisma, OpenAPI, or product notes, drop a UI screenshot, or point at a public
				GitHub repo. Get a live mock API with sample data in seconds.
			</p>
		</div>

		<div
			class="relative mt-8 rounded-xl border bg-surface shadow-sm transition-colors duration-150 {dragging
				? 'border-accent'
				: 'border-line'}"
			role="group"
			aria-label="Create a mock API"
			ondragenter={onDragEnter}
			ondragover={onDragOver}
			ondragleave={onDragLeave}
			ondrop={onDrop}
		>
			{#if dragging}
				<div
					class="pointer-events-none absolute inset-0 z-10 flex flex-col items-center justify-center gap-2 rounded-xl border-2 border-dashed border-accent bg-surface/95 text-[13px] text-accent"
				>
					<ImageIcon size={22} />
					<span>Drop a PNG, JPEG, or WebP screenshot to analyze it</span>
				</div>
			{/if}

			{#if file && previewUrl}
				<div class="flex items-center gap-3 border-b border-line p-3">
					<img
						src={previewUrl}
						alt="Selected screenshot preview"
						class="h-14 w-20 rounded-lg border border-line object-cover"
					/>
					<div class="min-w-0 flex-1">
						<p class="truncate text-[13px] font-medium">{file.name}</p>
						<p class="text-[12px] text-ink-3">
							Screenshot · {(file.size / 1024).toFixed(0)} KB · analyzed by the vision model
						</p>
					</div>
					<button
						type="button"
						class="inline-flex h-8 items-center gap-1.5 rounded-lg border border-line px-2.5 text-[13px] text-ink-2 transition-colors hover:bg-elevated hover:text-ink"
						onclick={clearFile}
					>
						<X size={14} /> Remove
					</button>
				</div>
			{/if}

			<label for="composer-input" class="sr-only">Schema, product notes, or GitHub URL</label>
			<textarea
				id="composer-input"
				bind:value={text}
				onpaste={onPaste}
				onkeydown={onComposerKeydown}
				disabled={submitting}
				rows="6"
				spellcheck="false"
				placeholder="Paste a SQL schema, Prisma model, OpenAPI JSON, product notes, or a GitHub repo URL…"
				class="block max-h-72 min-h-[132px] w-full resize-y bg-transparent px-4 py-3.5 font-mono text-[13px] leading-5 text-ink placeholder:font-sans placeholder:text-ink-3 focus:outline-none disabled:opacity-60"
			></textarea>

			<div class="flex flex-wrap items-center gap-2 border-t border-line px-3 py-2.5">
				<input
					bind:this={fileInput}
					type="file"
					accept="image/png,image/jpeg,image/webp"
					class="sr-only"
					id="screenshot-input"
					onchange={(event) => acceptFile(event.currentTarget.files?.[0])}
				/>
				<label
					for="screenshot-input"
					class="inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-lg border border-line px-2.5 text-[13px] text-ink-2 transition-colors hover:bg-elevated hover:text-ink"
				>
					<Upload size={14} /> Screenshot
				</label>

				{#if text.trim() || file}
					<div class="flex items-center gap-1.5 text-[12px] text-ink-3">
						<span>Detected:</span>
						{#if file}
							<span
								class="inline-flex h-6 items-center gap-1 rounded-[4px] bg-inferred-tint px-2 text-[12px] font-medium text-inferred"
							>
								<Sparkles size={12} /> Image
							</span>
						{:else}
							<select
								aria-label="Input type"
								class="h-6 rounded-[4px] border border-line bg-elevated px-1.5 text-[12px] font-medium text-ink"
								value={mode}
								onchange={(event) => (mode = event.currentTarget.value as ModeChoice)}
							>
								<option value="auto">
									{detected ? kindLabels[detected] : 'Choose type'} (auto)
								</option>
								<option value="sql">{kindLabels.sql}</option>
								<option value="prisma">{kindLabels.prisma}</option>
								<option value="openapi">{kindLabels.openapi}</option>
								<option value="notes">{kindLabels.notes}</option>
								<option value="github">{kindLabels.github}</option>
							</select>
						{/if}
					</div>
				{/if}

				{#if supportsEnrich}
					<label
						class="ml-1 inline-flex cursor-pointer items-center gap-1.5 text-[12px] text-ink-2"
						title="Asks Fireworks to add descriptions and realistic sample rows. Requires FIREWORKS_API_KEY."
					>
						<input type="checkbox" bind:checked={aiEnrich} class="h-3.5 w-3.5 accent-[var(--ms-accent)]" />
						Enrich with AI
					</label>
				{/if}

				<div class="ml-auto flex items-center gap-2">
					<button
						type="button"
						class="inline-flex h-9 items-center gap-2 rounded-lg bg-primary px-4 text-[13px] font-medium text-on-primary transition-opacity duration-150 hover:opacity-90 active:scale-[0.98] disabled:cursor-not-allowed disabled:opacity-40"
						onclick={generate}
						disabled={!canSubmit}
						aria-busy={submitting}
					>
						{#if submitting}
							<LoaderCircle size={15} class="animate-spin" />
						{:else if effectiveKind === 'notes' || effectiveKind === 'image'}
							<Sparkles size={15} />
						{:else}
							<ArrowRight size={15} />
						{/if}
						{buttonLabel}
					</button>
				</div>
			</div>

			{#if fileError}
				<p class="border-t border-line px-4 py-2 text-[12px] text-err" role="alert">{fileError}</p>
			{/if}
			{#if submitting && progress}
				<p class="border-t border-line px-4 py-2 text-[12px] text-ink-2" role="status">{progress}</p>
			{/if}
		</div>

		{#if !canSubmit && !submitting && !file && text.trim().length === 0}
			<p class="mt-2 px-1 text-[12px] text-ink-3">
				Drag a screenshot anywhere onto this card, or paste text to detect the input type.
			</p>
		{/if}

		{#if error}
			<div
				class="mt-3 rounded-xl border border-err/40 bg-err-tint px-4 py-3 text-[13px] leading-5 text-err"
				role="alert"
			>
				<p class="font-medium">{error}</p>
				{#if errorHint}
					<p class="mt-1 text-ink-2">{errorHint}</p>
				{/if}
			</div>
		{/if}

		<section class="mt-10" aria-labelledby="presets-heading">
			<div class="flex items-baseline justify-between">
				<h2 id="presets-heading" class="text-[16px] leading-6 font-medium">
					Or start from a ready-made API
				</h2>
				<span class="text-[12px] text-ink-3">One click · live in seconds</span>
			</div>

			{#if presetsLoading}
				<div class="mt-3 grid gap-3 sm:grid-cols-3">
					{#each [0, 1, 2] as index (index)}
						<div class="h-[148px] animate-pulse rounded-xl border border-line bg-surface"></div>
					{/each}
				</div>
			{:else if presetsError}
				<div class="mt-3 rounded-xl border border-line bg-surface px-4 py-4 text-[13px] text-ink-2">
					<p>Could not load presets: {presetsError}</p>
					<button
						type="button"
						class="mt-2 text-[13px] font-medium text-accent hover:underline"
						onclick={() => location.reload()}
					>
						Reload the page
					</button>
				</div>
			{:else}
				<div class="mt-3 grid gap-3 sm:grid-cols-3">
					{#each presetCards as preset (preset.slug)}
						<button
							type="button"
							class="group flex h-full flex-col rounded-xl border border-line bg-surface p-4 text-left transition-all duration-150 hover:border-line-control hover:bg-elevated active:scale-[0.99] disabled:opacity-60"
							onclick={() => launchPreset(preset.slug)}
							disabled={creatingSlug !== null}
							aria-busy={creatingSlug === preset.slug}
						>
							<span
								class="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-line bg-elevated text-ink-2"
							>
								{#if creatingSlug === preset.slug}
									<LoaderCircle size={16} class="animate-spin" />
								{:else}
									<preset.Icon size={16} />
								{/if}
							</span>
							<span class="mt-3 text-[14px] leading-5 font-medium">{preset.name}</span>
							<span class="mt-1 line-clamp-2 text-[12px] leading-[18px] text-ink-2"
								>{preset.description}</span
							>
							<span class="mt-auto flex items-center gap-2 pt-3 text-[12px] text-ink-3">
								<span class="font-mono tabular-nums">{preset.resources} tables</span>
								<span aria-hidden="true">·</span>
								<span class="font-mono tabular-nums">{preset.endpoints} endpoints</span>
								<ArrowRight
									size={13}
									class="ml-auto text-ink-3 transition-transform duration-150 group-hover:translate-x-0.5 group-hover:text-ink"
								/>
							</span>
						</button>
					{/each}
				</div>
			{/if}
		</section>

		<footer class="mt-12 flex flex-wrap items-center gap-x-4 gap-y-1 text-[12px] text-ink-3">
			<span class="inline-flex items-center gap-1.5"><FileText size={13} /> SQL, Prisma, OpenAPI, and GitHub imports run deterministically.</span>
			<span class="inline-flex items-center gap-1.5"><GitBranch size={13} /> Projects live on this server for 72 hours.</span>
		</footer>
	</main>
</div>
