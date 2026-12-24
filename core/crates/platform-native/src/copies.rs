//! `memcpy` and `memmove` of the Linux release on x86-64, which is built with musl.
//!
//! musl's own there move single bytes up to the next eighth and then `rep movsq`, which takes
//! the same tens of cycles to begin for three bytes as for three thousand. A daemon that answers
//! copies some hundred thousand times a second, three times in four less than 64 bytes (a cell
//! or a column of SQLite's, a string of JSON, a value moved), and spent a quarter of its time
//! in there, 5% with these (#850): what glibc does in a few moves without a loop. So do
//! these, with SSE2, which every x86-64 has. On aarch64 musl's own stay: its `memcpy` is ARM's,
//! in assembly, and under one soak it has 10% of the daemon's time there where this one has 12%
//! on x86-64, and `memmove` 0.01% (#860).
//!
//! One routine for both names: all of a copy of up to 64 bytes is read before any of it is
//! written, and a longer one goes from the end that the two ranges do not share. The linker
//! takes these for every call in the program, SQLite's and musl's own too, as they are there
//! before it looks into the C library, whose two are then never taken out of it.

/// The routine under each of `names`. System V: to, from and how many bytes in `rdi`, `rsi`
/// and `rdx`, the first of them given back in `rax`; every register it uses is the caller's
/// to lose, and it has no stack.
#[cfg(any(target_env = "musl", test))]
macro_rules! copy {
    ($($name:literal),+) => {
        core::arch::global_asm!(
            ".pushsection .text.pacer_copy,\"ax\",@progbits",
            ".p2align 4",
            $(
                concat!(".globl ", $name),
                concat!(".type ", $name, ",@function"),
                concat!($name, ":"),
            )+
            "    mov %rdi, %rax",
            "    cmp $16, %rdx",
            "    ja 3f",
            "    cmp $8, %edx",
            "    jae 2f",
            "    cmp $4, %edx",
            "    jae 1f",
            "    test %edx, %edx",
            "    je 0f",
            // One to three: the first, the one in the middle and the last, which are the same
            // byte where there is one.
            "    movzbl (%rsi), %ecx",
            "    movzbl -1(%rsi,%rdx), %r8d",
            "    mov %rdx, %r9",
            "    shr $1, %r9",
            "    movzbl (%rsi,%r9), %r10d",
            "    mov %cl, (%rdi)",
            "    mov %r10b, (%rdi,%r9)",
            "    mov %r8b, -1(%rdi,%rdx)",
            "0:  ret",
            // Four to seven, eight to sixteen, and so on: the first so many and the last so
            // many, which overlap where it is fewer than twice that.
            "1:  mov (%rsi), %ecx",
            "    mov -4(%rsi,%rdx), %r8d",
            "    mov %ecx, (%rdi)",
            "    mov %r8d, -4(%rdi,%rdx)",
            "    ret",
            "2:  mov (%rsi), %rcx",
            "    mov -8(%rsi,%rdx), %r8",
            "    mov %rcx, (%rdi)",
            "    mov %r8, -8(%rdi,%rdx)",
            "    ret",
            "3:  cmp $32, %rdx",
            "    ja 4f",
            "    movdqu (%rsi), %xmm0",
            "    movdqu -16(%rsi,%rdx), %xmm1",
            "    movdqu %xmm0, (%rdi)",
            "    movdqu %xmm1, -16(%rdi,%rdx)",
            "    ret",
            "4:  cmp $64, %rdx",
            "    ja 5f",
            "    movdqu (%rsi), %xmm0",
            "    movdqu 16(%rsi), %xmm1",
            "    movdqu -32(%rsi,%rdx), %xmm2",
            "    movdqu -16(%rsi,%rdx), %xmm3",
            "    movdqu %xmm0, (%rdi)",
            "    movdqu %xmm1, 16(%rdi)",
            "    movdqu %xmm2, -32(%rdi,%rdx)",
            "    movdqu %xmm3, -16(%rdi,%rdx)",
            "    ret",
            // More than 64. Where it goes to lies within what it comes from, further on: from
            // the end. Otherwise from the start, which is also right where it lies before.
            "5:  mov %rdi, %rcx",
            "    sub %rsi, %rcx",
            "    cmp %rdx, %rcx",
            "    jb 7f",
            // The last 64 are read first and written last: the loop ends within them.
            "    movdqu -64(%rsi,%rdx), %xmm4",
            "    movdqu -48(%rsi,%rdx), %xmm5",
            "    movdqu -32(%rsi,%rdx), %xmm6",
            "    movdqu -16(%rsi,%rdx), %xmm7",
            "    lea -64(%rdi,%rdx), %r8",
            "6:  movdqu (%rsi), %xmm0",
            "    movdqu 16(%rsi), %xmm1",
            "    movdqu 32(%rsi), %xmm2",
            "    movdqu 48(%rsi), %xmm3",
            "    movdqu %xmm0, (%rdi)",
            "    movdqu %xmm1, 16(%rdi)",
            "    movdqu %xmm2, 32(%rdi)",
            "    movdqu %xmm3, 48(%rdi)",
            "    add $64, %rsi",
            "    add $64, %rdi",
            "    cmp %r8, %rdi",
            "    jb 6b",
            "    movdqu %xmm4, (%r8)",
            "    movdqu %xmm5, 16(%r8)",
            "    movdqu %xmm6, 32(%r8)",
            "    movdqu %xmm7, 48(%r8)",
            "    ret",
            // And the first 64 here.
            "7:  movdqu (%rsi), %xmm4",
            "    movdqu 16(%rsi), %xmm5",
            "    movdqu 32(%rsi), %xmm6",
            "    movdqu 48(%rsi), %xmm7",
            "    lea (%rsi,%rdx), %rcx",
            "    lea (%rdi,%rdx), %r9",
            "    lea 64(%rdi), %r8",
            "8:  movdqu -16(%rcx), %xmm0",
            "    movdqu -32(%rcx), %xmm1",
            "    movdqu -48(%rcx), %xmm2",
            "    movdqu -64(%rcx), %xmm3",
            "    movdqu %xmm0, -16(%r9)",
            "    movdqu %xmm1, -32(%r9)",
            "    movdqu %xmm2, -48(%r9)",
            "    movdqu %xmm3, -64(%r9)",
            "    sub $64, %rcx",
            "    sub $64, %r9",
            "    cmp %r8, %r9",
            "    ja 8b",
            "    movdqu %xmm4, (%rdi)",
            "    movdqu %xmm5, 16(%rdi)",
            "    movdqu %xmm6, 32(%rdi)",
            "    movdqu %xmm7, 48(%rdi)",
            "    ret",
            $(concat!(".size ", $name, ", . - ", $name),)+
            ".popsection",
            options(att_syntax)
        );
    };
}

// And under one of Pacer's own, which stays in the release (`install/names.sh`): a crash report
// says it, and a test finds the other two at the same place (`pacer`'s `tests/cost.rs`).
#[cfg(target_env = "musl")]
copy!("memcpy", "memmove", "pacer_copy");

// Under a name of its own for the tests, which any Linux on x86-64 runs.
#[cfg(test)]
copy!("pacer_copy_under_test");

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    unsafe extern "C" {
        fn pacer_copy_under_test(to: *mut u8, from: *const u8, bytes: usize) -> *mut u8;
    }

    /// The C library's two names are this routine in a program built with musl: the linker
    /// took it and not the library's.
    #[cfg(target_env = "musl")]
    #[test]
    fn the_c_librarys_names_are_this_routine() {
        unsafe extern "C" {
            fn pacer_copy(to: *mut u8, from: *const u8, bytes: usize) -> *mut u8;
        }
        let ours = pacer_copy as *const () as usize;
        assert_eq!(libc::memcpy as *const () as usize, ours);
        assert_eq!(libc::memmove as *const () as usize, ours);
    }

    /// Bytes that say where they came from, and never the `0xEE` of a place not written.
    fn told(len: usize) -> Vec<u8> {
        (0..len).map(|at| (at * 7 % 199) as u8).collect()
    }

    const LENGTHS: [usize; 9] = [511, 512, 513, 1000, 4095, 4096, 4097, 70_000, 1 << 20];

    #[test]
    fn every_length_and_place_is_copied_and_nothing_beside_it() {
        let from = told(LENGTHS[8] + 64);
        let mut to = vec![0xEE_u8; LENGTHS[8] + 128];
        for bytes in (0..=300).chain(LENGTHS) {
            // Each place within sixteen of both, for the short ones; some for the long.
            let step = if bytes <= 300 { 1 } else { 5 };
            for from_at in (0..=17).step_by(step) {
                for to_at in (0..=17).step_by(step) {
                    let end = to_at + bytes;
                    // SAFETY: both ranges lie within their vectors, which are not the same.
                    let given = unsafe {
                        pacer_copy_under_test(
                            to.as_mut_ptr().add(to_at),
                            from.as_ptr().add(from_at),
                            bytes,
                        )
                    };
                    assert_eq!(given, to[to_at..].as_mut_ptr(), "{bytes} {from_at} {to_at}");
                    assert!(
                        to[to_at..end] == from[from_at..from_at + bytes],
                        "{bytes} from {from_at} to {to_at}"
                    );
                    assert!(
                        to[..to_at]
                            .iter()
                            .chain(&to[end..end + 64])
                            .all(|&b| b == 0xEE),
                        "{bytes} from {from_at} to {to_at} wrote beside it"
                    );
                    to[to_at..end].fill(0xEE);
                }
            }
        }
    }

    #[test]
    fn ranges_that_share_bytes_are_moved_as_if_through_a_copy() {
        for bytes in (0..=300).chain([511, 512, 513, 1000, 4097]) {
            for apart in (1..=130).chain([255, 256, 257, 600]) {
                for further_on in [false, true] {
                    let len = bytes + apart + 32;
                    let (from_at, to_at) = match further_on {
                        true => (16, 16 + apart),
                        false => (16 + apart, 16),
                    };
                    let mut moved = told(len);
                    let mut expected = moved.clone();
                    expected.copy_within(from_at..from_at + bytes, to_at);
                    let start = moved.as_mut_ptr();
                    // SAFETY: both ranges lie within the one vector, and the routine is asked
                    // to be right for ranges that share bytes.
                    unsafe { pacer_copy_under_test(start.add(to_at), start.add(from_at), bytes) };
                    assert!(
                        moved == expected,
                        "{bytes} by {apart}, further on: {further_on}"
                    );
                }
            }
        }
        // Onto itself.
        let mut same = told(500);
        let start = same.as_mut_ptr();
        // SAFETY: one range within the vector.
        unsafe { pacer_copy_under_test(start, start, 500) };
        assert!(same == told(500));
    }
}
