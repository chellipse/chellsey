-- | The expression AST. Every node carries the C type the generator
-- believes it has ('exprType'); "FuzzGen.TypeCheck" re-derives each one
-- from the leaves up and rejects the program on any disagreement.
--
-- 'exprType' is the type of the expression as written: a variable of array
-- type has its array type here, and array-to-pointer conversion happens
-- where it is used as an operand ('FuzzGen.CType.decay').
module FuzzGen.Expr
  ( UnOp (..)
  , BinOp (..)
  , Fixity (..)
  , IncOp (..)
  , TypeName (..)
  , Expr (..)
  , Node (..)
  , VarDecl (..)
  , Stmt (..)
  , FuncSig (..)
  , FuncDef (..)
  , StmtPath (..)
  , StmtSub (..)
  , FuncLoc (..)
  , Path
  , children
  , withChildren
  , subexprAt
  , modifyAt
  , universe
  , exprSize
  , varsOf
  , writesOf
  , hasSideEffect
  , callsOf
  , funcSig
  , ownGlobalWrites
  , stmtExprs
  , stmtVars
  , stmtWrites
  , stmtLoopVars
  , stmtCalls
  , subexprAtStmts
  , modifyAtStmts
  , subexprAtFunc
  , modifyAtFunc
  , unOpSymbol
  , binOpSymbol
  , incOpSymbol
  , isArithOp
  , isShiftOp
  , isComparisonOp
  , isBitwiseOp
  , isLogicalOp
  , isCompoundOp
  , typeName
  )
where

import Data.List (nub)
import FuzzGen.CType

data UnOp = Neg | Plus | BitNot | LogNot
  deriving (Eq, Show, Enum, Bounded)

data Fixity = Pre | Post
  deriving (Eq, Show, Enum, Bounded)

data IncOp = Inc | Dec
  deriving (Eq, Show, Enum, Bounded)

data BinOp
  = Mul
  | Div
  | Mod
  | Add
  | Sub
  | Shl
  | Shr
  | Lt
  | Gt
  | Le
  | Ge
  | Eq
  | Ne
  | BitAnd
  | BitXor
  | BitOr
  | LogAnd
  | LogOr
  deriving (Eq, Show, Enum, Bounded)

-- | A type name as written in a cast or @sizeof@: the type, plus the
-- specifier words (in source order) that spell its integer base type.
data TypeName = TypeName {tnSpecifiers :: [String], tnType :: CType}
  deriving (Eq, Show)

data Expr = Expr {exprType :: CType, exprNode :: Node}
  deriving (Eq, Show)

data Node
  = Var String
  | Lit String
  | Unary UnOp Expr
  | Binary BinOp Expr Expr
  | Cond Expr Expr Expr
  | Cast TypeName Expr
  | Comma Expr Expr
  | SizeofType TypeName
  | SizeofExpr Expr
  | Call String [Expr]
  | IndirectCall Expr [Expr]
  | IncDec Fixity IncOp String
  | Assign String Expr
  | CompoundAssign String BinOp Expr
  | AddrOf Expr
  | Deref Expr
  | Member Expr String
  | Index Expr [Integer] [Expr]
  | InitList [Expr]
  deriving (Eq, Show)

data VarDecl = VarDecl
  { vdName :: String
  , vdTypeName :: TypeName
  , vdInit :: Maybe Expr
  , vdOpaque :: Bool
  }
  deriving (Eq, Show)

data Stmt
  = SPrint Expr
  | SAssign String Expr
  | SIndexAssign String [Integer] [Expr] Expr
  | SDerefAssign String Expr
  | SPtrAssign String Expr
  | SLvalueAssign Expr Expr
  | SIf Expr [Stmt] [Stmt]
  | SFor String Int [Stmt]
  | SSwitch Expr [(Expr, [Stmt])] [Stmt]
  | SWhile Expr [Stmt]
  | SDoWhile [Stmt] Expr
  | SBreak
  | SContinue
  | SGoto String
  | SLabel String Stmt
  deriving (Eq, Show)

data FuncSig = FuncSig
  { fsRet :: CType
  , fsParams :: [CType]
  , fsWrites :: [String]
  }
  deriving (Eq, Show)

data FuncDef = FuncDef
  { fnName :: String
  , fnRet :: TypeName
  , fnParams :: [(String, TypeName)]
  , fnVars :: [VarDecl]
  , fnBody :: [Stmt]
  , fnReturn :: Expr
  }
  deriving (Eq, Show)

data StmtPath = AtStmt Int StmtSub
  deriving (Eq, Show)

data StmtSub
  = SubExpr
  | SubIndexAt Int
  | SubCond
  | SubThen StmtPath
  | SubElse StmtPath
  | SubLoop StmtPath
  | SubCase Int StmtPath
  | SubDefault StmtPath
  | SubLabel StmtPath
  deriving (Eq, Show)

data FuncLoc
  = LocReturn
  | LocBody StmtPath
  deriving (Eq, Show)

funcSig :: FuncDef -> FuncSig
funcSig fn = FuncSig (tnType (fnRet fn)) [tnType tn | (_, tn) <- fnParams fn] (ownGlobalWrites fn)

-- | Names this function body writes that are neither parameters nor
-- locals: global variables (scalar stores, array element stores, and
-- stores through a member lvalue rooted at a global). Used for
-- unsequenced-side-effect modelling of calls: a call may modify these.
-- Transitive closure over callees is added by 'FuzzGen.Program.funcEnvOf'.
ownGlobalWrites :: FuncDef -> [String]
ownGlobalWrites fn =
  nub [x | x <- concatMap stmtWrites (fnBody fn) ++ memberRoots ++ writesOf (fnReturn fn), x `notElem` locals]
  where
    locals = map fst (fnParams fn) ++ map vdName (fnVars fn)
    memberRoots = [root | s <- concatMap allStmts (fnBody fn), SLvalueAssign lhs _ <- [s], root <- take 1 (varsOf lhs)]
    allStmts s = s : concatMap allStmts (subStmts s)
    subStmts = \case
      SIf _ ts es -> ts ++ es
      SFor _ _ b -> b
      SSwitch _ cs d -> concatMap snd cs ++ d
      SWhile _ b -> b
      SDoWhile b _ -> b
      SLabel _ s -> [s]
      _ -> []

-- | A node's position: child indices from the root, in 'children' order.
type Path = [Int]

children :: Expr -> [Expr]
children (Expr _ n) = case n of
  Var _ -> []
  Lit _ -> []
  Unary _ a -> [a]
  Binary _ a b -> [a, b]
  Cond a b c -> [a, b, c]
  Cast _ a -> [a]
  Comma a b -> [a, b]
  SizeofType _ -> []
  SizeofExpr a -> [a]
  Call _ args -> args
  IndirectCall f args -> f : args
  IncDec {} -> []
  Assign _ a -> [a]
  CompoundAssign _ _ a -> [a]
  AddrOf a -> [a]
  Deref a -> [a]
  Member a _ -> [a]
  Index base _ as -> base : as
  InitList es -> es

-- | Replace the children (same count, same order as 'children').
withChildren :: Expr -> [Expr] -> Expr
withChildren e@(Expr ty n) cs = case (n, cs) of
  (Unary op _, [a]) -> Expr ty (Unary op a)
  (Binary op _ _, [a, b]) -> Expr ty (Binary op a b)
  (Cond {}, [a, b, c]) -> Expr ty (Cond a b c)
  (Cast tn _, [a]) -> Expr ty (Cast tn a)
  (Comma _ _, [a, b]) -> Expr ty (Comma a b)
  (SizeofExpr _, [a]) -> Expr ty (SizeofExpr a)
  (Call f old, args) | length old == length args -> Expr ty (Call f args)
  (IndirectCall _ old, f : args) | length old == length args -> Expr ty (IndirectCall f args)
  (Assign x _, [a]) -> Expr ty (Assign x a)
  (CompoundAssign x op _, [a]) -> Expr ty (CompoundAssign x op a)
  (Deref _, [a]) -> Expr ty (Deref a)
  (AddrOf _, [a]) -> Expr ty (AddrOf a)
  (Member _ f, [a]) -> Expr ty (Member a f)
  (Index _ dims _, b : as) | length dims >= length as -> Expr ty (Index b dims as)
  (InitList _, es) -> Expr ty (InitList es)
  (_, []) -> e
  _ -> error "withChildren: arity mismatch"

subexprAt :: Path -> Expr -> Maybe Expr
subexprAt [] e = Just e
subexprAt (i : is) e = case drop i (children e) of
  c : _ -> subexprAt is c
  [] -> Nothing

modifyAt :: Path -> (Expr -> Expr) -> Expr -> Expr
modifyAt [] f e = f e
modifyAt (i : is) f e =
  withChildren e [if j == i then modifyAt is f c else c | (j, c) <- zip [0 ..] (children e)]

-- | Every node with its path, parents before children.
universe :: Expr -> [(Path, Expr)]
universe = go []
  where
    go p e = (reverse p, e) : concat [go (i : p) c | (i, c) <- zip [0 ..] (children e)]

exprSize :: Expr -> Int
exprSize e@(Expr _ n) = base + sum (map exprSize (children e))
  where
    base = case n of
      IncDec {} -> 2
      AddrOf _ -> 2
      _ -> 1

varsOf :: Expr -> [String]
varsOf e =
  nub
    [ v
    | (_, Expr _ n) <- universe e
    , v <- case n of
        Var x -> [x]
        IncDec _ _ x -> [x]
        Assign x _ -> [x]
        CompoundAssign x _ _ -> [x]
        _ -> []
    ]

writesOf :: Expr -> [String]
writesOf e =
  nub
    [ v
    | (_, Expr _ n) <- universe e
    , v <- case n of
        IncDec _ _ x -> [x]
        Assign x _ -> [x]
        CompoundAssign x _ _ -> [x]
        _ -> []
    ]

hasSideEffect :: Expr -> Bool
hasSideEffect = not . null . writesOf

callsOf :: Expr -> [String]
callsOf e = nub [f | (_, Expr _ (Call f _)) <- universe e]

stmtExprs :: Stmt -> [Expr]
stmtExprs = \case
  SPrint e -> [e]
  SAssign _ e -> [e]
  SIndexAssign _ _ idxs e -> idxs ++ [e]
  SDerefAssign _ e -> [e]
  SPtrAssign _ e -> [e]
  SLvalueAssign lhs rhs -> [lhs, rhs]
  SIf c ts es -> c : concatMap stmtExprs ts ++ concatMap stmtExprs es
  SFor _ _ body -> concatMap stmtExprs body
  SSwitch c cases def -> c : concatMap (concatMap stmtExprs . snd) cases ++ concatMap stmtExprs def
  SWhile c body -> c : concatMap stmtExprs body
  SDoWhile body c -> concatMap stmtExprs body ++ [c]
  SLabel _ s -> stmtExprs s
  _ -> []

stmtVars :: Stmt -> [String]
stmtVars = nub . go
  where
    go = \case
      SPrint e -> varsOf e
      SAssign x e -> x : varsOf e
      SIndexAssign a _ idxs e -> a : concatMap varsOf idxs ++ varsOf e
      SDerefAssign p e -> p : varsOf e
      SPtrAssign p e -> p : varsOf e
      SLvalueAssign lhs rhs -> varsOf lhs ++ varsOf rhs
      SIf c ts es -> varsOf c ++ concatMap go ts ++ concatMap go es
      SFor iv _ body -> concatMap (filter (/= iv) . go) body
      SSwitch c cases def -> varsOf c ++ concatMap (concatMap go . snd) cases ++ concatMap go def
      SWhile c body -> varsOf c ++ concatMap go body
      SDoWhile body c -> concatMap go body ++ varsOf c
      SLabel _ s -> go s
      _ -> []

stmtWrites :: Stmt -> [String]
stmtWrites = nub . go
  where
    go = \case
      SPrint e -> writesOf e
      SAssign x e -> x : writesOf e
      SIndexAssign a _ idxs e -> a : concatMap writesOf idxs ++ writesOf e
      SDerefAssign p e -> p : writesOf e
      SPtrAssign p e -> p : writesOf e
      SLvalueAssign lhs rhs -> writesOf lhs ++ writesOf rhs
      SIf c ts es -> writesOf c ++ concatMap go ts ++ concatMap go es
      SFor iv _ body -> concatMap (filter (/= iv) . go) body
      SSwitch c cases def -> writesOf c ++ concatMap (concatMap go . snd) cases ++ concatMap go def
      SWhile c body -> writesOf c ++ concatMap go body
      SDoWhile body c -> concatMap go body ++ writesOf c
      SLabel _ s -> go s
      _ -> []

stmtLoopVars :: Stmt -> [String]
stmtLoopVars = \case
  SIf _ ts es -> concatMap stmtLoopVars ts ++ concatMap stmtLoopVars es
  SFor iv _ body -> iv : concatMap stmtLoopVars body
  SSwitch _ cases def -> concatMap (concatMap stmtLoopVars . snd) cases ++ concatMap stmtLoopVars def
  SWhile _ body -> concatMap stmtLoopVars body
  SDoWhile body _ -> concatMap stmtLoopVars body
  SLabel _ s -> stmtLoopVars s
  _ -> []

stmtCalls :: Stmt -> [String]
stmtCalls = nub . concatMap callsOf . stmtExprs

atMay :: [a] -> Int -> Maybe a
atMay xs i = case drop i xs of
  x : _ -> Just x
  [] -> Nothing

subexprAtStmts :: StmtPath -> [Stmt] -> Maybe Expr
subexprAtStmts (AtStmt i sub) ss = case drop i ss of
  s : _ -> case (sub, s) of
    (SubExpr, SPrint e) -> Just e
    (SubExpr, SAssign _ e) -> Just e
    (SubIndexAt j, SIndexAssign _ _ idxs _) -> idxs `atMay` j
    (SubExpr, SIndexAssign _ _ _ e) -> Just e
    (SubExpr, SDerefAssign _ e) -> Just e
    (SubExpr, SPtrAssign _ e) -> Just e
    (SubExpr, SLvalueAssign _ rhs) -> Just rhs
    (SubIndexAt j, SLvalueAssign (Expr _ (Index _ _ idxs)) _) -> idxs `atMay` j
    (SubCond, SIf c _ _) -> Just c
    (SubCond, SSwitch c _ _) -> Just c
    (SubCond, SWhile c _) -> Just c
    (SubCond, SDoWhile _ c) -> Just c
    (SubThen p, SIf _ ts _) -> subexprAtStmts p ts
    (SubElse p, SIf _ _ es) -> subexprAtStmts p es
    (SubLoop p, SFor _ _ body) -> subexprAtStmts p body
    (SubLoop p, SWhile _ body) -> subexprAtStmts p body
    (SubLoop p, SDoWhile body _) -> subexprAtStmts p body
    (SubCase ci p, SSwitch _ cases _) -> case cases `atMay` ci of
      Just (_, body) -> subexprAtStmts p body
      Nothing -> Nothing
    (SubDefault p, SSwitch _ _ def) -> subexprAtStmts p def
    (SubLabel p, SLabel _ s) -> subexprAtStmts p [s]
    _ -> Nothing
  [] -> Nothing

modifyAtStmts :: StmtPath -> (Expr -> Expr) -> [Stmt] -> [Stmt]
modifyAtStmts (AtStmt i sub) f ss =
  [if j == i then go s else s | (j, s) <- zip [0 ..] ss]
  where
    go = \case
      SPrint e | SubExpr <- sub -> SPrint (f e)
      SAssign x e | SubExpr <- sub -> SAssign x (f e)
      SIndexAssign a dims idxs e -> case sub of
        SubIndexAt j -> SIndexAssign a dims [if k == j then f idx else idx | (k, idx) <- zip [0 ..] idxs] e
        SubExpr -> SIndexAssign a dims idxs (f e)
        _ -> SIndexAssign a dims idxs e
      SDerefAssign p e | SubExpr <- sub -> SDerefAssign p (f e)
      SPtrAssign p e | SubExpr <- sub -> SPtrAssign p (f e)
      SLvalueAssign (Expr lt (Index lb dims idxs)) rhs -> case sub of
        SubIndexAt j -> SLvalueAssign (Expr lt (Index lb dims [if k == j then f idx else idx | (k, idx) <- zip [0 ..] idxs])) rhs
        SubExpr -> SLvalueAssign (Expr lt (Index lb dims idxs)) (f rhs)
        _ -> SLvalueAssign (Expr lt (Index lb dims idxs)) rhs
      SLvalueAssign lhs rhs | SubExpr <- sub -> SLvalueAssign lhs (f rhs)
      SIf c ts es -> case sub of
        SubCond -> SIf (f c) ts es
        SubThen p -> SIf c (modifyAtStmts p f ts) es
        SubElse p -> SIf c ts (modifyAtStmts p f es)
        _ -> SIf c ts es
      SFor iv n body | SubLoop p <- sub -> SFor iv n (modifyAtStmts p f body)
      SSwitch c cases def -> case sub of
        SubCond -> SSwitch (f c) cases def
        SubCase ci p -> SSwitch c [if j == ci then (lab, modifyAtStmts p f body) else (lab, body) | (j, (lab, body)) <- zip [0 ..] cases] def
        SubDefault p -> SSwitch c cases (modifyAtStmts p f def)
        _ -> SSwitch c cases def
      SWhile c body -> case sub of
        SubCond -> SWhile (f c) body
        SubLoop p -> SWhile c (modifyAtStmts p f body)
        _ -> SWhile c body
      SDoWhile body c -> case sub of
        SubCond -> SDoWhile body (f c)
        SubLoop p -> SDoWhile (modifyAtStmts p f body) c
        _ -> SDoWhile body c
      SLabel lab s | SubLabel p <- sub -> SLabel lab (case modifyAtStmts p f [s] of [s'] -> s'; _ -> s)
      s -> s

subexprAtFunc :: FuncLoc -> Path -> FuncDef -> Maybe Expr
subexprAtFunc loc path fn = case loc of
  LocReturn -> subexprAt path (fnReturn fn)
  LocBody sp -> subexprAt path =<< subexprAtStmts sp (fnBody fn)

modifyAtFunc :: FuncLoc -> Path -> (Expr -> Expr) -> FuncDef -> FuncDef
modifyAtFunc loc path f fn = case loc of
  LocReturn -> fn {fnReturn = modifyAt path f (fnReturn fn)}
  LocBody sp -> fn {fnBody = modifyAtStmts sp (modifyAt path f) (fnBody fn)}

unOpSymbol :: UnOp -> String
unOpSymbol = \case
  Neg -> "-"
  Plus -> "+"
  BitNot -> "~"
  LogNot -> "!"

binOpSymbol :: BinOp -> String
binOpSymbol = \case
  Mul -> "*"
  Div -> "/"
  Mod -> "%"
  Add -> "+"
  Sub -> "-"
  Shl -> "<<"
  Shr -> ">>"
  Lt -> "<"
  Gt -> ">"
  Le -> "<="
  Ge -> ">="
  Eq -> "=="
  Ne -> "!="
  BitAnd -> "&"
  BitXor -> "^"
  BitOr -> "|"
  LogAnd -> "&&"
  LogOr -> "||"

incOpSymbol :: IncOp -> String
incOpSymbol = \case
  Inc -> "++"
  Dec -> "--"

isArithOp, isShiftOp, isComparisonOp, isBitwiseOp, isLogicalOp, isCompoundOp :: BinOp -> Bool
isArithOp = (`elem` [Mul, Div, Mod, Add, Sub])
isShiftOp = (`elem` [Shl, Shr])
isComparisonOp = (`elem` [Lt, Gt, Le, Ge, Eq, Ne])
isBitwiseOp = (`elem` [BitAnd, BitXor, BitOr])
isLogicalOp = (`elem` [LogAnd, LogOr])
isCompoundOp = (`elem` [Add, Sub, Mul, Div, Mod, Shl, Shr, BitAnd, BitXor, BitOr])

-- | A type name with the canonical spelling of its base kind (or, for a
-- struct/union, its full structural spelling).
typeName :: CType -> TypeName
typeName ty = TypeName ws ty
  where
    ws = case structBase ty of
      Just sty -> [spellStructType sty]
      Nothing -> canonicalSpelling (baseKind ty)
    structBase = \case
      sty@(TStruct _) -> Just sty
      sty@(TUnion _) -> Just sty
      TPtr t -> structBase t
      TArray t _ -> structBase t
      TFunPtr r _ -> structBase r
      _ -> Nothing
    baseKind = \case
      TInt k -> k
      TPtr t -> baseKind t
      TArray t _ -> baseKind t
      TFunPtr r _ -> baseKind r
      _ -> error "typeName: struct/union base kind"
