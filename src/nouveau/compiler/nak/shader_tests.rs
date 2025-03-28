use crate::ir::{Function, SSAValue, Shader, ShaderModel};
use crate::parser::WithDefaultParser;
use crate::sm50::ShaderModel50;
use std::collections::{hash_map::Entry, HashMap, HashSet};
use std::fmt::Display;

const PARSER_SHADER_SOURCES: &[&str] = &[
    r#"
block.u 0 L0 [] -> {
 %ur1 = copy rZ
 %r2  = ipa.pass a[0x7c] rZ
 %r3  = mufu..rcp %r2
 %r4  = ipa.pass a[0x80] rZ
 %r5  = fmul.ftz %r4 %r3
 %r6  = ipa.pass a[0x84] rZ
 %r7  = fmul.ftz %r6 %r3
 %r8  = ipa.pass a[0x88] rZ
 %r9  = fmul.ftz %r8 %r3
 %r10 = ipa.pass a[0x8c] rZ
 %r11 = fmul.ftz %r10 %r3
        reg_out { %r5, %r7, %r9, %r11 }
        exit
} -> []
"#,
    r#"
block.u 0 L1 [] -> {
       %r1       = s2r sr[0x21]
       %r2       = s2r sr[0x22]
       %r3       = s2r sr[0x23]
       %ur4      = copy 0x7
       %r5       = iadd3 %r2 %r3 rZ
       %r6       = lea (%r5 << 7) + %r1
       %ur7      = copy 0x5
       %ur8      = copy 0x20
       %ur9      = copy 0xffffffe0
       %r10      = lop3LUT[0xc0] %r6 %ur9 rZ
       %r11      = s2r sr[0x0]
       %r12      = iadd3 %r10 %r11 rZ
       %ur13     = copy 0x1
       %ur14     = copy c[0x1][0x20]
       %ur15     = copy c[0x1][0x24]
       %ur16     = copy 0x2
       %r17      = shf.l.w.i32 %r12 rZ %ur16
       %r18      = copy %r17
       %r19      = prmpt %r17 [0x4444] rZ
       %r20 %p22 = iadd3 %ur14 %r18 rZ
       %r21      = iadd3x %ur15 %r19 rZ %p22 pF
       %r23      = ld.global.a64.constant.b32 [{%r20 %r21}]
       %p24      = isetp.ge.u32 %ur7 %r23
@!p24              bra L0
} -> [1, 10]
block 1 L4 [0] -> {
       %r25      = copy 0x30
       %r26      = copy c[0x1][0x30]
       %r27      = copy c[0x1][0x34]
       %r28 %p30 = iadd3 %r26 %r18 rZ
       %r29      = iadd3x %r27 %r19 rZ %p30 pF
       %b31      = bclear
       %b32      = bssy %b31 pT L2
       %r33      = bmov.32 %b32
                   bra L3
} -> [2]
block 2 L3 [1, 9] -> {
       %b34      = bclear
       %b35      = bssy %b34 pT L5
       %r36      = bmov.32 %b35
       %r37      = ld.global.a64.strong.gpu.b32 [{%r28 %r29}]
       %r38      = iadd3 %r37 %ur13 rZ
                   st.global.a64.strong.gpu.b32 [{%r28 %r29}] %r38
       %p39      = isetp.lt.u32 %r12 %r37
@!p39              bra L6
} -> [3, 4]
block 3 L8 [2] -> {
       %r40      = copy 0x2
                   phi_src φ0 = %r40
                   bra L7
} -> [6]
block 4 L6 [2] -> {
       %r41      = copy 0xffffffff
                   bra L9
} -> [5]
block 5 L9 [4] -> {
       %r42      = copy 0xffffffff
                   phi_src φ0 = %r42
                   bra L7
} -> [6]
block 6 L7 [3, 5] -> {
                   phi_dst %r43 = φ0
       %b44      = bmov.32 %r36
                   bsync %b44 pT
                   nop L5
       %r45      = copy 0x3
       %p46      = isetp.lt.u32 %r43 %r45
@!p46              bra L10
} -> [7, 9]
block.u 7 L12 [6] -> {
                   bra L11
} -> [8]
block 8 L11 [7] -> {
       %b47      = bmov.32 %r33
                   bsync %b47 pT
                   nop L2
       %p48      = copy pT
       %r49      = vote.any %p48
       %r50      = brev %r49
       %r51      = flo.samt %r50
       %p52      = isetp.eq.i32 %r11 %r51
       %r53      = sel !%p52 rZ 0x1
       %r54      = copy 0x10
       %r55      = copy c[0x1][0x10]
       %r56      = copy c[0x1][0x14]
       %r57 %p59 = iadd3 %r55 %r18 rZ
       %r58      = iadd3x %r56 %r19 rZ %p59 pF
                   st.global.a64.strong.gpu.b32 [{%r57 %r58}] %r53
       %r60      = copy 0xffffffff
                   bra L13
} -> [11]
block 9 L10 [6] -> {
                   bra L3
} -> [2]
block 10 L0 [0] -> {
       %r61      = copy 0xffffffff
                   bra L13
} -> [11]
block.u 11 L13 [8, 10] -> {
       %r62      = copy 0xffffffff
                   exit
} -> []
"#,
];

fn parse_shader_body(body: &str) -> Vec<Function> {
    let res = Function::parse(body);
    let (rest, functions) = match res {
        Ok(x) => x,
        Err(e) => {
            let e = e.with_full_text(body);
            eprintln!("{e}");
            panic!("Error compiling shader!");
        }
    };
    assert!(
        rest == "",
        "Unrecognized tokens remains after shader parsing"
    );
    vec![functions]
}

trait ShaderExt: Display {
    fn from_source<'a>(sm: &'a dyn ShaderModel, source: &str) -> Shader<'a>;

    /// We cannot easily detect formal equivalence between
    /// two programs, this method only tests for basic SSA equivalence.
    /// So that two programs with the same opcodes that use different
    /// SSA indices can be considered equivalent.
    fn is_equivalent(&self, other: &str) -> Result<(), String>;

    fn assert_equivalence(&self, other: &str) {
        let Err(res) = self.is_equivalent(other) else {
            return;
        };
        eprintln!("Shaders differ!");
        eprintln!("{}", res);
        eprintln!("Original:\n{self}");
        eprintln!("Expected:\n{other}");
        panic!("Shader equivalence failed");
    }
}

impl ShaderExt for Shader<'_> {
    fn from_source<'a>(sm: &'a dyn ShaderModel, source: &str) -> Shader<'a> {
        Shader {
            info: Default::default(),
            sm,
            functions: parse_shader_body(source),
        }
    }

    fn is_equivalent(&self, other: &str) -> Result<(), String> {
        let other = parse_shader_body(other);
        assert_eq!(self.functions.len(), 1);
        assert_eq!(other.len(), 1);

        let mut ssa_map = HashMap::new();
        let mut ssa_used = HashSet::new();

        let this = &self.functions[0];
        let mut other = other.into_iter().next().unwrap();
        if this.blocks.len() != other.blocks.len() {
            return Err(format!("Number of CFG blocks differs"));
        }
        for (block, oblock) in this.blocks.iter().zip(other.blocks.iter_mut()) {
            let label = block.label;
            if label != oblock.label {
                return Err(format!(
                    "Block label differs: {label} != {}",
                    oblock.label
                ));
            }
            if block.uniform != oblock.uniform {
                return Err(format!("Block {label} uniformity differs"));
            }
            if block.instrs.len() != oblock.instrs.len() {
                return Err(format!("Block {label} instruction differs"));
            }
            let instrs = block.instrs.iter().zip(oblock.instrs.iter_mut());
            for (instr, oinstr) in instrs {
                let mut map_ssa = |a: SSAValue, b: &mut SSAValue| {
                    let found = ssa_map.entry(*b);
                    let found = match found {
                        Entry::Occupied(x) => *x.get(),
                        Entry::Vacant(x) => {
                            if ssa_used.contains(&a) {
                                return Err(format!(
                                    "Cannot find equivalent SSA value for {b}"
                                ));
                            }
                            ssa_used.insert(a);
                            *x.insert(a)
                        }
                    };
                    if a != found {
                        return Err(format!("Problem mapping {b} into {a}, expected: {found} from previous instrs"));
                    }
                    *b = a;
                    Ok(())
                };

                let dst_ssa = instr.dsts().iter().flat_map(|x| x.iter_ssa());
                let odst_ssa =
                    oinstr.dsts_mut().iter_mut().flat_map(|x| x.iter_ssa_mut());
                for (a, b) in dst_ssa.zip(odst_ssa) {
                    map_ssa(*a, b)?;
                }

                let src_ssa = instr.srcs().iter().flat_map(|x| x.iter_ssa());
                let osrc_ssa =
                    oinstr.srcs_mut().iter_mut().flat_map(|x| x.iter_ssa_mut());

                for (a, b) in src_ssa.zip(osrc_ssa) {
                    map_ssa(*a, b)?;
                }

                // How do we compare Ops?
                // Well, we print them and compare the strings
                let instr = instr.to_string();
                let oinstr = oinstr.to_string();
                if instr != oinstr {
                    return Err(format!("Instructions differ:\n| Expected: {instr}\n| Found: {oinstr}"));
                }
            }
        }
        Ok(())
    }
}

#[test]
fn test_parser() {
    let model = ShaderModel50::new(50);
    for (i, source) in PARSER_SHADER_SOURCES.iter().enumerate() {
        let shader = Shader::from_source(&model, source);
        let shader_txt = format!("{shader}");
        assert_eq!(
            source.trim(),
            shader_txt.trim(),
            "Error with shader source {i}"
        );
    }
}

fn assert_optimization_equivalence_with(
    before: &str,
    after: &str,
    opt: impl FnOnce(&mut Shader),
) {
    let model = ShaderModel50::new(50);
    let mut shader = Shader::from_source(&model, before);
    opt(&mut shader);
    shader.optimize();
    shader.assert_equivalence(after);
}

fn assert_optimization_equivalence(before: &str, after: &str) {
    assert_optimization_equivalence_with(before, after, |s| s.optimize())
}

#[test]
fn test_opt_b2i2b() {
    assert_optimization_equivalence(
        r#"
block.u 0 L0 [] -> {
 %r1      = copy c[0][0]
 null %p2 = suld.p.2d.strong.gpu {%r1 %r1} %r1 0xf
 %r3      = sel %p2 rZ 0x1
 %p4      = isetp.ne.i32 %r3 rZ
 %r5      = sel %p4 14 15
            out.final { %r5 }
            exit
} -> []
"#,
        r#"
block.u 0 L0 [] -> {
 %r5      = copy c[0][0]
 null %p1 = suld.p.2d.strong.gpu {%r5 %r5} %r5 0xf
 %r10     = sel !%p1 0xe 0xf
            out.final { %r10 }
            exit
} -> []
"#,
    );
}

#[test]
fn test_opt_copy() {
    // Taken from vkgears
    assert_optimization_equivalence(
        r#"
block.u 0 L0 [] -> {
 %ur41            = copy c[0x0][0x54]
 {%r42 %r43 %r44} = ald 0x1 a[0x90] c=3
 %r45             = fmul.ftz %ur41 %r44
                    out.final { %r45 }
                    exit
} -> []
"#,
        r#"
block.u 0 L0 [] -> {
 {%r42 %r43 %r44} = ald 0x1 a[0x90] c=3
 %r45             = fmul.ftz c[0x0][0x54] %r44
                    out.final { %r45 }
                    exit
} -> []
"#,
    );
}

#[test]
fn test_opt_copy_modifiers() {
    // Check that bnot is copied too.
    assert_optimization_equivalence(
        r#"
block.u 0 L0 [] -> {
 %r10     = copy c[0x0][0x54]
 %p1      = isetp.eq.u32 %r10 0
 %p2 null = plop3 !%p1 0 0 LUT[0xf0] LUT[0]
 %r3      = copy c[0x0][0x10]
 %r5      = sel %p2 %r3 rZ
            out.final { %r5 }
            exit
} -> []
"#,
        r#"
block.u 0 L0 [] -> {
 %p1 = isetp.eq.u32 c[0x0][0x54] 0x0
 %r2 = sel !%p1 c[0x0][0x10] rZ
       out.final { %r2 }
       exit
} -> []
"#,
    );
    // Here instead, modifier cannot be copied
    // (iadd2 does not support float modifiers)
    assert_optimization_equivalence(
        r#"
block.u 0 L0 [] -> {
 %r1  = copy c[0][0]
 %r2  = fadd -|%r1| 0x80000000
 %r3  = iadd2 %r2 5
        out.final { %r3 }
        exit
} -> []
"#,
        r#"
block.u 0 L0 [] -> {
 %r1  = fadd -|c[0][0]| 0x80000000
 %r2  = iadd2 %r1 5
        out.final { %r2 }
        exit
} -> []
"#,
    );
}

#[test]
fn test_opt_jump_threads() {
    // L1 directly jumps to the next block
    // we can remove it directly
    assert_optimization_equivalence_with(
        r#"
block.u 0 L0 [] -> {
%r10     = copy c[0x0][0x54]
           bra L1
} -> [1]

block.u 1 L1 [0] -> {
           bra L2
} -> [2]

block.u 2 L2 [1] -> {
           out.final { %r10 }
           exit
} -> []
"#,
        r#"
block.u 0 L0 [] -> {
%r10     = copy c[0x0][0x54]
} -> [1]
block.u 1 L2 [0] -> {
           out.final { %r10 }
           exit
} -> []
"#,
        |s| s.opt_jump_thread(),
    );
}
