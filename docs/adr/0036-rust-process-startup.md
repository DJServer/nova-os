# 0036. Supply a common entry point for Rust user programs

**Status.** Accepted.

**Decision.** Keep the assembly entry stub in the user library and pass the original RSP and argument register to a bounded stack decoder. Expose borrowed strings to the application and exit with its returned status. Wrap the existing byte output gate in a fallible Rust API and a formatting writer. Place the Rust GOT in the writable ELF segment in the general linker script.

**Consequences.** Rust applications can use the same startup and output code without defining their own assembly entry point. Programs launched through the original spawn operation receive an empty argument list. The library keeps the console’s ASCII and LF contract. Existing assembly applications can continue calling the gate directly.
