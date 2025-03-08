use crate::ir::{Function, Shader, ShaderInfo, ShaderModel};
use crate::parser::WithDefaultParser;
use crate::sm50::ShaderModel50;

const SHADER_SOURCES: &[&str] = &[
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

pub fn create_shader<'a>(
    sm: &'a dyn ShaderModel,
    info: ShaderInfo,
    functions: Vec<Function>,
) -> Shader<'a> {
    Shader {
        info,
        sm,
        functions,
    }
}

#[test]
fn test_parser() {
    let model = ShaderModel50::new(50);
    for (i, source) in SHADER_SOURCES.iter().enumerate() {
        let info = ShaderInfo::default();
        let body = parse_shader_body(source);
        let shader = create_shader(&model, info, body);
        let shader_txt = format!("{shader}");
        assert_eq!(
            source.trim(),
            shader_txt.trim(),
            "Error with shader source{i}"
        );
    }
}
