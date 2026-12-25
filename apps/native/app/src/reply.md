## What I checked

I went through the **exported helpers** and their callers. Most are fine, *one* is not: `parseRange` in [src/range.ts](https://example.com/src/range.ts) drops the last item when the end is open. ~~The cache was my first suspect~~, but it is not involved.

### Findings

1. `parseRange` treats an open end as exclusive
   - only `"5-"` style input is affected
   - callers that pass both ends are correct
     - including the ones in `apps/web`
2. `formatRange` has no test for a single value
3. The rest match their documentation

- [x] Read every caller
- [x] Fix the open end
- [ ] Add the missing test

> The range is inclusive on both sides.
>
> > An open end means "to the last item".

| Input | Before | After | Affected callers |
| :-- | --: | --: | --- |
| `1-3` | 3 | 3 | none |
| `5-` | 4 | 5 | the pager and the log viewer, which both ask for everything from a given line |
| `7` | 1 | 1 | none |

The change itself is small:

```ts
export function parseRange(input: string, length: number): [number, number] {
  const [start, end] = input.split("-");
  // An open end runs to the last item, inclusive.
  const last = end === "" ? length : Number(end ?? start);
  return [Number(start), Math.min(last, length)];
}
```

---

And the same rule on the Rust side, for reference:

```rust
/// Clamps an open or oversized end to the last item.
pub fn last_item(end: Option<usize>, length: usize) -> usize {
    end.map_or(length, |end| end.min(length))
}
```

Run `npm test` to confirm. More background is at https://example.com/ranges.
