/* Self-contained C11 translation unit (no main()) exercising struct layout,
 * bitfield RMW masks, constant lookup-table decay, and bytecode switch dispatch
 * for ObjectCompileOnly (-c) and FrontendOnly (-fsyntax-only) benchmarking.
 */
#include <stddef.h>
#include <stdint.h>

struct EdgBenchHeader {
    uint32_t opcode : 6;
    uint32_t mode : 4;
    uint32_t reg_dst : 5;
    uint32_t reg_lhs : 5;
    uint32_t reg_rhs : 5;
    uint32_t flags : 7;
};

struct EdgBenchVmState {
    uint64_t regs[32];
    uint64_t memory[256];
    uint32_t pc;
    uint32_t status;
};

static const uint64_t kCrcPolyTable[16] = {
    0x0000000000000000ULL, 0x1021102110211021ULL, 0x2042204220422042ULL, 0x3063306330633063ULL,
    0x4084408440844084ULL, 0x50A550A550A550A5ULL, 0x60C660C660C660C6ULL, 0x70E770E770E770E7ULL,
    0x8108810881088108ULL, 0x9129912991299129ULL, 0xA14AA14AA14AA14AULL, 0xB16BB16BB16BB16BULL,
    0xC18CC18CC18CC18CULL, 0xD1ADD1ADD1ADD1ADULL, 0xE1CEE1CEE1CEE1CEULL, 0xF1EFF1EFF1EFF1EFULL
};

uint64_t edg_bench_vm_step(
    struct EdgBenchVmState *vm,
    const struct EdgBenchHeader *program,
    size_t program_len
) {
    uint64_t checksum = 0ULL;
    while ((size_t)vm->pc < program_len) {
        struct EdgBenchHeader inst = program[vm->pc++];
        uint64_t a = vm->regs[inst.reg_lhs];
        uint64_t b = vm->regs[inst.reg_rhs];
        uint64_t out = 0ULL;
        switch (inst.opcode & 15U) {
            case 0U: out = a + b; break;
            case 1U: out = a - b; break;
            case 2U: out = a ^ b; break;
            case 3U: out = a & b; break;
            case 4U: out = a | b; break;
            case 5U: out = (a << (b & 31ULL)) | (a >> (64ULL - ((b & 31ULL) | 1ULL))); break;
            case 6U: out = a * (b | 1ULL); break;
            case 7U: out = vm->memory[(a + b) & 255ULL]; break;
            case 8U: vm->memory[a & 255ULL] = b; out = b; break;
            case 9U: out = kCrcPolyTable[(a ^ b) & 15ULL]; break;
            case 10U: out = (a > b) ? (a - b) : (b - a); break;
            case 11U: out = ~a ^ kCrcPolyTable[inst.mode & 15U]; break;
            case 12U: out = (a >> 3U) + (b << 2U); break;
            case 13U: out = a + (uint64_t)inst.flags; break;
            case 14U: vm->status ^= inst.flags; out = (uint64_t)vm->status; break;
            default: return checksum ^ out;
        }
        vm->regs[inst.reg_dst] = out;
        checksum = (checksum * 1315423911ULL) ^ out;
    }
    return checksum;
}
