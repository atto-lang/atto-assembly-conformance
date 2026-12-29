# Trusted static AOT experiment

Run `cargo run --manifest-path pilot/Cargo.toml` on x86-64 Linux. Build dependencies use the Atto lexer and parser to admit a single synchronous parameterless int main returning a closed expression with integer literals, addition, subtraction and multiplication. Every intermediate must fit i32. The build writes program.atab and links one Cranelift object into the host. No bytecode dispatch or runtime compilation takes place.

The host exercises two Volucro domains. A quota charge reserves the full 256-byte guest region even though the compiled policy allows access to only 64 bytes. This excludes native stack, code and compiler overhead. One tenant's reservation failure and retirement must leave the other's invocation working.

This fixture statically trusts the checked-in source and build toolchain. Do not use it to admit untrusted modules. It does not implement OresVM loading, general Atto compilation, hardware isolation, or dynamic memory growth. Volucro's transitive Wasm engine is not used to execute this module.
