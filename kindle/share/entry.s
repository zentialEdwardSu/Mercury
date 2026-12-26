@ ARM glibc startup. Pass main, argc, argv, init, fini, rtld_fini and stack_end.
.text
.global _start
.type _start,%function
_start:
    mov fp, #0
    mov lr, #0
    pop {r1}
    mov r2, sp
    push {r2}
    push {r0}
    mov r3, #0
    push {r3}
    ldr r0, 2f
1:  add r0, pc, r0
    bl __libc_start_main
    udf #0
2:  .word main - (1b + 8)
