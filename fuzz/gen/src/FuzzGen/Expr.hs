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
  , TypeName (..)
  , Expr (..)
  , Node (..)
  , Path
  , children
  , withChildren
  , subexprAt
  , modifyAt
  , universe
  , exprSize
  , varsOf
  , unOpSymbol
  , binOpSymbol
  , isArithOp
  , isShiftOp
  , isComparisonOp
  , isBitwiseOp
  , isLogicalOp
  , typeName
  )
where

import Data.List (nub)
import FuzzGen.CType

data UnOp = Neg | Plus | BitNot | LogNot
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
  deriving (Eq, Show)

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

-- | Replace the children (same count, same order as 'children').
withChildren :: Expr -> [Expr] -> Expr
withChildren e@(Expr ty n) cs = case (n, cs) of
  (Unary op _, [a]) -> Expr ty (Unary op a)
  (Binary op _ _, [a, b]) -> Expr ty (Binary op a b)
  (Cond {}, [a, b, c]) -> Expr ty (Cond a b c)
  (Cast tn _, [a]) -> Expr ty (Cast tn a)
  (Comma _ _, [a, b]) -> Expr ty (Comma a b)
  (SizeofExpr _, [a]) -> Expr ty (SizeofExpr a)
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
exprSize e = 1 + sum (map exprSize (children e))

varsOf :: Expr -> [String]
varsOf e = nub [v | (_, Expr _ (Var v)) <- universe e]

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

isArithOp, isShiftOp, isComparisonOp, isBitwiseOp, isLogicalOp :: BinOp -> Bool
isArithOp = (`elem` [Mul, Div, Mod, Add, Sub])
isShiftOp = (`elem` [Shl, Shr])
isComparisonOp = (`elem` [Lt, Gt, Le, Ge, Eq, Ne])
isBitwiseOp = (`elem` [BitAnd, BitXor, BitOr])
isLogicalOp = (`elem` [LogAnd, LogOr])

-- | A type name with the canonical spelling of its base kind.
typeName :: CType -> TypeName
typeName ty = TypeName (canonicalSpelling (baseKind ty)) ty
  where
    baseKind = \case
      TInt k -> k
      TPtr t -> baseKind t
      TArray t _ -> baseKind t
