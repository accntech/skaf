//! Assembly of equation starter forms from editable slots and operators.
use super::{Gallery, Recipe, Section, Template};
use skaf_docs_model::math::LimLoc::{SubSup, UndOvr};

macro_rules! form {
    ($id:literal, $label:expr, $linear:expr $(, $limits:expr)?) => {
        Template {
            id: $id,
            label: $label,
            recipe:Recipe{linear: $linear,
            limits: form!(@limits $($limits)?),},
        }
    };
    (@limits) => { None };
    (@limits $limits:expr) => { Some($limits) };
}

macro_rules! menu {
    ($id:literal, $label:literal; $($heading:literal => [$($item:expr),* $(,)?]),+ $(,)?) => {
        Gallery {
            id: $id,
            label: $label,
            groups: &[$(Section{title:$heading,items:&[$($item),*]}),+],
        }
    };
}

pub const STRUCTURES: &[Gallery] = &[
    menu!("fraction", "Fractions";
        "Fraction layout" => [
            form!("frac.stacked", "Numerator above denominator", r"\form{fraction stack ? ?}"),
            form!("frac.skewed", "Numerator raised on a slant", r"\form{fraction slant ? ?}"),
            form!("frac.linear", "Numerator and denominator in a line", r"\form{fraction slash ? ?}"),
            form!("frac.nobar", "Stacked pair without a rule", r"\form{fraction atop ? ?}"),
        ],
        "Ratios and derivatives" => [
            form!("frac.half", "Unity divided by two", r"\form{fraction stack 1 2}"),
            form!("frac.pi2", "Half of π", r"\form{fraction stack π 2}"),
            form!("frac.dydx", "Ordinary derivative", r"\form{fraction stack dy dx}"),
            form!("frac.partial", "Partial derivative with respect to t", "∂f/∂t"),
            form!("frac.DyDx", "Ratio of finite increments", r"\form{fraction stack Δy Δx}"),
            form!("frac.delta", "Ratio of variations", "δs/δt"),
        ],
    ),
    menu!("script", "Scripts";
        "Right of a base" => [
            form!("script.sub", "Index below the base", r"\form{scripts below ? ? ?}"),
            form!("script.sup", "Exponent above the base", r"\form{scripts above ? ? ?}"),
            form!("script.subsup", "Both scripts on the right", r"\form{scripts both ? ? ?}"),
            form!("script.x2", "Square of a variable", r"\form{scripts above x ? 2}"),
            form!("script.xy2", "Square of an indexed variable", r"\form{scripts both x y 2}"),
            form!("script.eiwt", "Complex oscillation", r"\form{scripts above e ? −iωt}"),
        ],
        "Left of a base" => [
            form!("script.pre", "Two scripts to the left", r"\form{scripts left ? ? ?}"),
            form!("script.pre1n", "Indexed tensor example", "_1^n▒T"),
        ],
    ),
    menu!("radical", "Roots";
        "Square roots" => [
            form!("rad.sqrt", "Root with no visible index", r"\form{root hidden}"),
            form!("rad.sqrt2", "Root with a visible 2", r"\form{root 2}"),
            form!("rad.hyp", "Length from perpendicular components", "√(u^2+v^2)"),
        ],
        "Other degrees" => [
            form!("rad.cbrt", "Root of degree three", r"\form{root 3}"),
            form!("rad.nth", "Root with an editable degree", r"\form{root ?}"),
        ],
        "Polynomial roots" => [form!("rad.quadratic", "Two roots of pu²+qu+r", "(−q±√(q^2−4pr))/(2p)")],
    ),
    menu!("integral", "Integrals";
        "Open paths and regions" => [
            form!("int.plain", "Single, no bounds", r"\form{aggregate ∫ none}"),
            form!("int.double", "Double, no bounds", r"\form{aggregate ∬ none}"),
            form!("int.triple", "Triple, no bounds", r"\form{aggregate ∭ none}"),
        ],
        "Closed paths and regions" => [
            form!("int.contour", "Closed curve, no bounds", r"\form{aggregate ∮ none}"),
            form!("int.surface", "Closed surface, no bounds", r"\form{aggregate ∯ none}"),
            form!("int.volume", "Closed volume, no bounds", r"\form{aggregate ∰ none}"),
        ],
        "Bounds at the side" => [
            form!("int.limits", "Single with side bounds", r"\form{aggregate ∫ range}", SubSup),
            form!("int.doubleLimits", "Double with side bounds", r"\form{aggregate ∬ range}", SubSup),
            form!("int.tripleLimits", "Triple with side bounds", r"\form{aggregate ∭ range}", SubSup),
            form!("int.contourLimits", "Closed curve with side bounds", r"\form{aggregate ∮ range}", SubSup),
            form!("int.surfaceLimits", "Closed surface with side bounds", r"\form{aggregate ∯ range}", SubSup),
            form!("int.volumeLimits", "Closed volume with side bounds", r"\form{aggregate ∰ range}", SubSup),
        ],
        "Bounds above and below" => [
            form!("int.stacked", "Single with centered bounds", r"\form{aggregate ∫ range}", UndOvr),
            form!("int.doubleStacked", "Double with centered bounds", r"\form{aggregate ∬ range}", UndOvr),
            form!("int.tripleStacked", "Triple with centered bounds", r"\form{aggregate ∭ range}", UndOvr),
            form!("int.contourStacked", "Closed curve with centered bounds", r"\form{aggregate ∮ range}", UndOvr),
            form!("int.surfaceStacked", "Closed surface with centered bounds", r"\form{aggregate ∯ range}", UndOvr),
            form!("int.volumeStacked", "Closed volume with centered bounds", r"\form{aggregate ∰ range}", UndOvr),
        ],
        "Variables of integration" => [
            form!("int.dx", "Integrate with respect to x", r"\form{differential x}"),
            form!("int.dy", "Integrate with respect to y", r"\form{differential y}"),
            form!("int.dtheta", "Integrate with respect to θ", r"\form{differential θ}"),
        ],
    ),
    menu!("largeOperator", "Indexed operators";
        "Arithmetic and algebra" => [
            form!("nary.sum", "Sum without indices", r"\form{aggregate ∑ none}"),
            form!("nary.prod", "Product without indices", r"\form{aggregate ∏ none}"),
            form!("nary.coprod", "Coproduct without indices", r"\form{aggregate ∐ none}"),
            form!("nary.oplus", "Direct sum operator", r"\form{aggregate ⨁ none}"),
            form!("nary.otimes", "Tensor product operator", r"\form{aggregate ⨂ none}"),
            form!("nary.odot", "Circled dot operator", r"\form{aggregate ⨀ none}"),
        ],
        "Centered indices" => [
            form!("nary.sumLimits", "Sum with upper and lower bounds", r"\form{aggregate ∑ range}", UndOvr),
            form!("nary.prodLimits", "Product with upper and lower bounds", r"\form{aggregate ∏ range}", UndOvr),
            form!("nary.coprodLimits", "Coproduct with upper and lower bounds", r"\form{aggregate ∐ range}", UndOvr),
            form!("nary.sumLower", "Sum with a bound underneath", r"\form{aggregate ∑ lower}", UndOvr),
            form!("nary.prodLower", "Product with a bound underneath", r"\form{aggregate ∏ lower}", UndOvr),
            form!("nary.coprodLower", "Coproduct with a bound underneath", r"\form{aggregate ∐ lower}", UndOvr),
        ],
        "Side indices" => [
            form!("nary.sumScripts", "Sum with both bounds on the right", r"\form{aggregate ∑ range}", SubSup),
            form!("nary.prodScripts", "Product with both bounds on the right", r"\form{aggregate ∏ range}", SubSup),
            form!("nary.coprodScripts", "Coproduct with both bounds on the right", r"\form{aggregate ∐ range}", SubSup),
            form!("nary.sumSub", "Sum with a subscript bound", r"\form{aggregate ∑ lower}", SubSup),
        ],
        "Sets and logic" => [
            form!("nary.union", "Take the union", r"\form{aggregate ⋃ none}"),
            form!("nary.intersection", "Take the intersection", r"\form{aggregate ⋂ none}"),
            form!("nary.uplus", "Multiset sum operator", r"\form{aggregate ⨄ none}"),
            form!("nary.sqcup", "Square join operator", r"\form{aggregate ⨆ none}"),
            form!("nary.or", "Disjunction", r"\form{aggregate ⋁ none}"),
            form!("nary.and", "Conjunction", r"\form{aggregate ⋀ none}"),
            form!("nary.unionLower", "Union over a lower index", r"\form{aggregate ⋃ lower}", UndOvr),
            form!("nary.intersectionLower", "Intersection over a lower index", r"\form{aggregate ⋂ lower}", UndOvr),
            form!("nary.unionLimits", "Union bounded above and below", r"\form{aggregate ⋃ range}", UndOvr),
            form!("nary.intersectionLimits", "Intersection bounded above and below", r"\form{aggregate ⋂ range}", UndOvr),
            form!("nary.unionScripts", "Union with bounds on the right", r"\form{aggregate ⋃ range}", SubSup),
            form!("nary.intersectionScripts", "Intersection with bounds on the right", r"\form{aggregate ⋂ range}", SubSup),
            form!("nary.orLimits", "Disjunction over an index range", r"\form{aggregate ⋁ range}", UndOvr),
            form!("nary.andLimits", "Conjunction over an index range", r"\form{aggregate ⋀ range}", UndOvr),
        ],
        "Example terms" => [
            form!("nary.sum0n", "Add terms indexed from zero", "∑_(j=0)^n▒⬚", UndOvr),
            form!("nary.binomial", "Add counts of subsets", "∑_j▒〖(m¦j)〗", UndOvr),
            form!("nary.double", "Sum over two indices", "∑_(1≤r≤m,1≤s≤n)▒〖h(r,s)〗", UndOvr),
            form!("nary.prodA", "Multiply entries of a sequence", "∏_(j=1)^m▒A_j", UndOvr),
            form!("nary.unionXY", "Join a family of pairwise intersections", "⋃_(j=1)^n▒〖(X_j∩Y_j)〗", UndOvr),
        ],
    ),
    menu!("bracket", "Delimiters";
        "Enclose an expression" => [
            form!("brk.paren", "Round pair", r"\form{fence () 1}"),
            form!("brk.square", "Square pair", r"\form{fence [] 1}"),
            form!("brk.brace", "Curly pair", r"\form{fence {} 1}"),
            form!("brk.angle", "Inner-product brackets", r"\form{fence ⟨⟩ 1}"),
            form!("brk.dbl", "Double square pair", r"\form{fence ⟦⟧ 1}"),
            form!("brk.floor", "Round downward", r"\form{fence ⌊⌋ 1}"),
            form!("brk.ceil", "Round upward", r"\form{fence ⌈⌉ 1}"),
            form!("brk.abs", "Absolute-value bars", r"\form{fence || 1}"),
            form!("brk.norm", "Norm bars", r"\form{fence ‖‖ 1}"),
        ],
        "Mark interval endpoints" => [
            form!("brk.outward", "Both square ends facing out", r"\form{fence ][ 1}"),
            form!("brk.leftSquare", "Two opening square ends", r"\form{fence [[ 1}"),
            form!("brk.rightSquare", "Two closing square ends", r"\form{fence ]] 1}"),
        ],
        "Insert middle bars" => [
            form!("brk.parenSep", "Two operands in parentheses", r"\form{fence () 2}"),
            form!("brk.braceSep", "Set with a condition", r"\form{fence {} 2}"),
            form!("brk.angleSep", "Bra and ket", r"\form{fence ⟨⟩ 2}"),
            form!("brk.angleSep2", "Bra, operator and ket", r"\form{fence ⟨⟩ 3}"),
        ],
        "Use one side" => [
            form!("brk.leftParen", "Opening round delimiter", r"\form{fence (. 1}"),
            form!("brk.rightParen", "Closing round delimiter", r"\form{fence .) 1}"),
            form!("brk.leftSquareOnly", "Opening square delimiter", r"\form{fence [. 1}"),
            form!("brk.rightSquareOnly", "Closing square delimiter", r"\form{fence .] 1}"),
            form!("brk.leftBrace", "Opening curly delimiter", r"\form{fence {. 1}"),
            form!("brk.rightBrace", "Closing curly delimiter", r"\form{fence .} 1}"),
            form!("brk.leftBar", "Opening vertical rule", r"\form{fence |. 1}"),
            form!("brk.leftAngle", "Opening angle delimiter", r"\form{fence ⟨. 1}"),
        ],
        "Stack terms or cases" => [
            form!("brk.stack2", "Two aligned rows", r"\form{lines stack 2}"),
            form!("brk.stack3", "Three aligned rows", r"\form{lines stack 3}"),
            form!("brk.cases2", "Piecewise expression with two rows", r"\form{lines cases 2}"),
            form!("brk.cases3", "Piecewise expression with three rows", r"\form{lines cases 3}"),
            form!("brk.casesAbs", "Absolute magnitude as two cases", "|t|={█(t,&t≥0@−t,&t<0)┤"),
            form!("brk.binom", "Choose, round pair", r"\form{choose () ? ?}"),
            form!("brk.binomAngle", "Choose, angle pair", r"\form{choose ⟨⟩ ? ?}"),
            form!("brk.nk", "Choose k from n", r"\form{choose () n k}"),
            form!("brk.nk2", "Choose k from n with angle brackets", r"\form{choose ⟨⟩ n k}"),
        ],
    ),
    menu!("function", "Functions";
        "Angle, sine family" => [
            form!("fn.sin", "Sine of an angle", r"\form{function sin direct ?}"),
            form!("fn.csc", "Reciprocal of sine", r"\form{function csc direct ?}"),
            form!("fn.asin", "Angle from its sine", r"\form{function sin inverse ?}"),
            form!("fn.acsc", "Angle from its cosecant", r"\form{function csc inverse ?}"),
        ],
        "Angle, cosine family" => [
            form!("fn.cos", "Cosine of an angle", r"\form{function cos direct ?}"),
            form!("fn.sec", "Reciprocal of cosine", r"\form{function sec direct ?}"),
            form!("fn.acos", "Angle from its cosine", r"\form{function cos inverse ?}"),
            form!("fn.asec", "Angle from its secant", r"\form{function sec inverse ?}"),
        ],
        "Angle, tangent family" => [
            form!("fn.tan", "Tangent of an angle", r"\form{function tan direct ?}"),
            form!("fn.cot", "Reciprocal of tangent", r"\form{function cot direct ?}"),
            form!("fn.atan", "Angle from its tangent", r"\form{function tan inverse ?}"),
            form!("fn.acot", "Angle from its cotangent", r"\form{function cot inverse ?}"),
        ],
        "Hyperbolic functions" => [
            form!("fn.sinh", "Hyperbolic sine at a point", r"\form{function sinh direct ?}"),
            form!("fn.cosh", "Hyperbolic cosine at a point", r"\form{function cosh direct ?}"),
            form!("fn.tanh", "Hyperbolic tangent at a point", r"\form{function tanh direct ?}"),
            form!("fn.csch", "Reciprocal of hyperbolic sine", r"\form{function csch direct ?}"),
            form!("fn.sech", "Reciprocal of hyperbolic cosine", r"\form{function sech direct ?}"),
            form!("fn.coth", "Reciprocal of hyperbolic tangent", r"\form{function coth direct ?}"),
        ],
        "Inverse hyperbolic functions" => [
            form!("fn.asinh", "Argument from hyperbolic sine", r"\form{function sinh inverse ?}"),
            form!("fn.acosh", "Argument from hyperbolic cosine", r"\form{function cosh inverse ?}"),
            form!("fn.atanh", "Argument from hyperbolic tangent", r"\form{function tanh inverse ?}"),
            form!("fn.acsch", "Argument from hyperbolic cosecant", r"\form{function csch inverse ?}"),
            form!("fn.asech", "Argument from hyperbolic secant", r"\form{function sech inverse ?}"),
            form!("fn.acoth", "Argument from hyperbolic cotangent", r"\form{function coth inverse ?}"),
        ],
        "Example arguments" => [
            form!("fn.sintheta", "Sine of angle θ", r"\form{function sin direct θ}"),
            form!("fn.cos2x", "Cosine at twice an angle", r"\form{function cos direct 2x}"),
            form!("fn.tanIdentity", "Tangent as a ratio", "tan⁡t=(sin⁡t)/(cos⁡t)"),
        ],
    ),
    menu!("accent", "Accents and marks";
        "Time derivatives" => [
            form!("acc.dot", "One derivative dot", r"\form{accent ̇ ?}"),
            form!("acc.ddot", "Two derivative dots", r"\form{accent ̈ ?}"),
            form!("acc.dddot", "Three derivative dots", r"\form{accent ⃛ ?}"),
        ],
        "Letters with combining marks" => [
            form!("acc.hat", "Circumflex above a symbol", r"\form{accent ̂ ?}"),
            form!("acc.check", "Caron above a symbol", r"\form{accent ̌ ?}"),
            form!("acc.acute", "Acute mark above a symbol", r"\form{accent ́ ?}"),
            form!("acc.grave", "Grave mark above a symbol", r"\form{accent ̀ ?}"),
            form!("acc.breve", "Breve above a symbol", r"\form{accent ̆ ?}"),
            form!("acc.tilde", "Tilde above a symbol", r"\form{accent ̃ ?}"),
            form!("acc.bar", "Straight accent line", r"\form{accent ̅ ?}"),
            form!("acc.dbar", "Two straight accent lines", r"\form{accent ̿ ?}"),
            form!("acc.xbar", "Mean of the x values", r"\form{accent ̅ x}"),
        ],
        "Vectors and directional marks" => [
            form!("acc.leftArrow", "Vector pointing left", r"\form{accent ⃖ ?}"),
            form!("acc.rightArrow", "Vector pointing right", r"\form{accent ⃗ ?}"),
            form!("acc.bothArrow", "Arrow pointing both ways", r"\form{accent ⃡ ?}"),
            form!("acc.leftHarpoon", "Harpoon pointing left", r"\form{accent ⃐ ?}"),
            form!("acc.rightHarpoon", "Harpoon pointing right", r"\form{accent ⃑ ?}"),
            form!("acc.vecA", "Arrow above A", r"\form{accent ⃗ A}"),
            form!("acc.vecAB", "Line through points A and B", r"\form{accent ⃡ AB}"),
        ],
        "Call out part of a formula" => [
            form!("acc.overbrace", "Curly group on top", r"\form{brace over plain}"),
            form!("acc.underbrace", "Curly group underneath", r"\form{brace under plain}"),
            form!("acc.braceAbove", "Top brace with a label", r"\form{brace over caption}"),
            form!("acc.braceBelow", "Bottom brace with a label", r"\form{brace under caption}"),
            form!("acc.boxed", "Enclose in a rectangle", r"\form{box}"),
            form!("acc.boxedPythagoras", "Highlight the right-triangle identity", "▭(p^2+q^2=r^2)"),
            form!("acc.overbar", "Rule over an expression", r"\form{rule over ?}"),
            form!("acc.underbar", "Rule under an expression", r"\form{rule under ?}"),
            form!("acc.notAxorB", "Complement of an exclusive disjunction", r"\form{rule over A⊕B}"),
        ],
    ),
    menu!("limitLog", "Limits and logarithms";
        "Logarithms" => [
            form!("lim.log", "Log without a displayed base", r"\form{function log direct ?}"),
            form!("lim.logBase", "Log with a base slot", r"\form{function log base ?}"),
            form!("lim.ln", "Log to base e", r"\form{function ln direct ?}"),
        ],
        "Approach and extrema" => [
            form!("lim.lim", "Limit with a condition below", r"\form{function lim condition ?}"),
            form!("lim.min", "Least value subject to a condition", r"\form{function min condition ?}"),
            form!("lim.max", "Greatest value subject to a condition", r"\form{function max condition ?}"),
            form!("lim.e", "An approximation that approaches e", "lim┬(m→∞)⁡〖(1+1/m)^m〗"),
            form!("lim.maxExample", "Maximum of a cubed expression on an interval", "max┬(−1≤t≤1)⁡〖(1−t^2)^3〗"),
        ],
    ),
    menu!("operator", "Relations and arrows";
        "Assignment and definitions" => [
            form!("op.colonEq", "Define with colon-equals", r"\form{symbol define}"),
            form!("op.eqeq", "Compare with two equals signs", r"\form{symbol compare}"),
            form!("op.plusEq", "Add and assign", r"\form{symbol add-assign}"),
            form!("op.minusEq", "Subtract and assign", r"\form{symbol subtract-assign}"),
            form!("op.defEq", "Definition relation", r"\form{symbol definition}"),
            form!("op.measured", "Measured-by relation", r"\form{symbol measure}"),
            form!("op.delta", "Equality marked with a triangle", r"\form{symbol delta}"),
        ],
        "Labels over arrows" => [
            form!("op.leftArrowAbove", "Label above a left arrow", r"\form{label over ⟵ ?}"),
            form!("op.rightArrowAbove", "Label above a right arrow", r"\form{label over ⟶ ?}"),
            form!("op.bothArrowAbove", "Label above a two-way arrow", r"\form{label over ⟷ ?}"),
            form!("op.LeftArrowAbove", "Label above a reverse implication", r"\form{label over ⟸ ?}"),
            form!("op.RightArrowAbove", "Label above an implication", r"\form{label over ⟹ ?}"),
            form!("op.BothArrowAbove", "Label above an equivalence arrow", r"\form{label over ⟺ ?}"),
            form!("op.yields", "Reaction arrow labeled yields", r"\form{label over ⟶ yields}"),
            form!("op.deltaArrow", "Arrow marked with a change", "⟶┴Δ"),
        ],
        "Labels under arrows" => [
            form!("op.leftArrowBelow", "Label under a left arrow", r"\form{label under ⟵ ?}"),
            form!("op.rightArrowBelow", "Label under a right arrow", r"\form{label under ⟶ ?}"),
            form!("op.bothArrowBelow", "Label under a two-way arrow", r"\form{label under ⟷ ?}"),
            form!("op.LeftArrowBelow", "Label under a reverse implication", r"\form{label under ⟸ ?}"),
            form!("op.RightArrowBelow", "Label under an implication", r"\form{label under ⟹ ?}"),
            form!("op.BothArrowBelow", "Label under an equivalence arrow", r"\form{label under ⟺ ?}"),
        ],
        "Annotated equality" => [
            form!("op.colonEqAbove", "Reason above a definition", r"\form{label over ≔ ?}"),
            form!("op.eqAbove", "Reason above an equals sign", r"\form{label over = ?}"),
        ],
    ),
    menu!("matrix", "Matrices";
        "Row and column vectors" => [
            form!("mat.1x2", "Row with two components", r"\form{matrix empty 1 2 bare}"),
            form!("mat.1x3", "Row with three components", r"\form{matrix empty 1 3 bare}"),
            form!("mat.2x1", "Column with two components", r"\form{matrix empty 2 1 bare}"),
            form!("mat.3x1", "Column with three components", r"\form{matrix empty 3 1 bare}"),
        ],
        "Rectangular arrays" => [
            form!("mat.2x2", "Two rows and two columns", r"\form{matrix empty 2 2 bare}"),
            form!("mat.2x3", "Two rows and three columns", r"\form{matrix empty 2 3 bare}"),
            form!("mat.3x2", "Three rows and two columns", r"\form{matrix empty 3 2 bare}"),
            form!("mat.3x3", "Three rows and three columns", r"\form{matrix empty 3 3 bare}"),
            form!("mat.paren", "Two by two, round frame", r"\form{matrix empty 2 2 ()}"),
            form!("mat.square", "Two by two, square frame", r"\form{matrix empty 2 2 []}"),
            form!("mat.det", "Determinant of order two", r"\form{matrix empty 2 2 ||}"),
            form!("mat.norm", "Norm of a two by two array", r"\form{matrix empty 2 2 ‖‖}"),
        ],
        "Diagonal arrays" => [
            form!("mat.id2", "Identity of order two", r"\form{matrix unit 2 2 bare}"),
            form!("mat.id2zeros", "Two diagonal ones with open off-diagonals", r"\form{matrix diagonal 2 2 bare}"),
            form!("mat.id3", "Identity of order three", r"\form{matrix unit 3 3 bare}"),
            form!("mat.id3zeros", "Three diagonal ones with open off-diagonals", r"\form{matrix diagonal 3 3 bare}"),
            form!("mat.identityN", "Identity for arbitrary order", "[■(1&0&⋯&0@0&1&⋱&⋮@⋮&⋱&⋱&0@0&⋯&0&1)]"),
        ],
        "Continuations" => [
            form!("mat.cdots", "Dots centered on the line", r"\form{symbol center-dots}"),
            form!("mat.ldots", "Dots along the baseline", r"\form{symbol low-dots}"),
            form!("mat.vdots", "Dots between rows", r"\form{symbol vertical-dots}"),
            form!("mat.ddots", "Dots descending to the right", r"\form{symbol falling-dots}"),
            form!("mat.adots", "Dots ascending to the right", r"\form{symbol rising-dots}"),
            form!("mat.sparse", "Array of symbolic dimensions", "(■(b_(11)&⋯&b_(1q)@⋮&⋱&⋮@b_(p1)&⋯&b_(pq)))"),
        ],
    ),
];
