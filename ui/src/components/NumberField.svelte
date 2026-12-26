<script lang="ts">
  let { id, value, invalid, onchange }: { id: string; value: number; invalid: boolean; onchange: (value: number) => void } =
    $props();

  const parse = (text: string) => (text.trim() === '' ? NaN : Number(text));

  // What was typed stays as typed ("0.", "1e", "") until the value is set from elsewhere.
  let typed = $state('');
  const text = $derived(Object.is(parse(typed), value) ? typed : Number.isNaN(value) ? '' : String(value));
</script>

<input
  {id}
  type="text"
  inputmode="decimal"
  autocomplete="off"
  spellcheck="false"
  value={text}
  aria-invalid={invalid}
  aria-describedby={invalid ? id.replace('option-', 'problem-') : undefined}
  oninput={(e) => {
    typed = e.currentTarget.value;
    onchange(parse(typed));
  }}
/>

<style>
  input {
    flex: none;
    width: 72px;
    text-align: right;
  }

  input[aria-invalid='true'] {
    border-color: var(--problem);
  }
</style>
