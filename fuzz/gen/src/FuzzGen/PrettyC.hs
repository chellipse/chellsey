{-# LANGUAGE OverloadedStrings #-}

-- | Printing C source. Expressions get the minimal parentheses the C
-- grammar needs (6.5's precedence ladder); a printing mistake shows up in
-- calibration as a gcc/clang disagreement or a compile error.
module FuzzGen.PrettyC
  ( prettyExpr
  , prettyExprAt
  , typeNameDoc
  , declarator
  , renderDoc
  , renderExpr
  )
where

import Data.List (intercalate)
import FuzzGen.CType
import FuzzGen.Expr
import Prettyprinter
import Prettyprinter.Render.String (renderString)

renderDoc :: Doc ann -> String
renderDoc = renderString . layoutPretty (LayoutOptions Unbounded)

renderExpr :: Expr -> String
renderExpr = renderDoc . prettyExpr

-- | Grammar levels, loosest first: comma 0, assignment 1 (unused), ?: 2,
-- || 3, && 4, | 5, ^ 6, & 7, equality 8, relational 9, shift 10,
-- additive 11, multiplicative 12, cast 13, unary 14, primary 15.
precedence :: Expr -> Int
precedence (Expr _ n) = case n of
  Comma _ _ -> 0
  Assign _ _ -> 1
  CompoundAssign {} -> 1
  Cond {} -> 2
  Binary op _ _ -> binaryPrecedence op
  Cast _ _ -> 13
  Unary _ _ -> 14
  IncDec Pre _ _ -> 14
  AddrOf _ -> 14
  Deref _ -> 14
  SizeofType _ -> 14
  SizeofExpr _ -> 14
  IncDec Post _ _ -> 15
  Member {} -> 15
  Index {} -> 15
  Call _ _ -> 15
  IndirectCall _ _ -> 15
  InitList _ -> 15
  Var _ -> 15
  Lit _ -> 15

binaryPrecedence :: BinOp -> Int
binaryPrecedence = \case
  LogOr -> 3
  LogAnd -> 4
  BitOr -> 5
  BitXor -> 6
  BitAnd -> 7
  Eq -> 8
  Ne -> 8
  Lt -> 9
  Gt -> 9
  Le -> 9
  Ge -> 9
  Shl -> 10
  Shr -> 10
  Add -> 11
  Sub -> 11
  Mul -> 12
  Div -> 12
  Mod -> 12

prettyExpr :: Expr -> Doc ann
prettyExpr = prettyExprAt 0

-- | Print at a grammar level, parenthesizing when the expression is looser.
prettyExprAt :: Int -> Expr -> Doc ann
prettyExprAt level e
  | precedence e < level = parens (raw e)
  | otherwise = raw e

raw :: Expr -> Doc ann
raw (Expr _ node) = case node of
  Var x -> pretty x
  Lit s -> pretty s
  -- "- -x", never "--x"
  Unary op a -> pretty (unOpSymbol op) <> spaceIfSame op a <> prettyExprAt 13 a
  Binary op a b ->
    let p = binaryPrecedence op
     in prettyExprAt p a <+> pretty (binOpSymbol op) <+> prettyExprAt (p + 1) b
  Cond c a b -> prettyExprAt 3 c <+> "?" <+> prettyExprAt 0 a <+> ":" <+> prettyExprAt 2 b
  Cast tn a -> parens (typeNameDoc tn) <> prettyExprAt 13 a
  Comma a b -> prettyExprAt 0 a <> "," <+> prettyExprAt 1 b
  SizeofType tn -> "sizeof" <> parens (typeNameDoc tn)
  SizeofExpr a
    | precedence a >= 14 -> "sizeof" <+> prettyExprAt 14 a
    | otherwise -> "sizeof" <> parens (prettyExpr a)
  Call f args -> pretty f <> parens (hsep (punctuate "," (map (prettyExprAt 1) args)))
  IndirectCall f args -> prettyExprAt 15 f <> parens (hsep (punctuate "," (map (prettyExprAt 1) args)))
  IncDec Pre op x -> pretty (incOpSymbol op) <> pretty x
  IncDec Post op x -> pretty x <> pretty (incOpSymbol op)
  Assign x a -> pretty x <+> "=" <+> prettyExprAt 1 a
  CompoundAssign x op a -> pretty x <+> pretty (binOpSymbol op ++ "=") <+> prettyExprAt 1 a
  AddrOf a -> "&" <> prettyExprAt 14 a
  Deref a -> "*" <> prettyExprAt 14 a
  Member base field ->
    prettyExprAt 15 base
      <> (if isPtrBase base then "->" else ".")
      <> pretty field
    where
      isPtrBase e = case decay (exprType e) of
        TPtr _ -> True
        _ -> False
  Index base _ idxs -> prettyExprAt 15 base <> foldMap (brackets . prettyExpr) idxs
  InitList es -> "{" <> hsep (punctuate ", " (map prettyExpr es)) <> "}"
  where
    spaceIfSame op = \case
      Expr _ (Unary op2 _) | op == op2 && op `elem` [Neg, Plus] -> " "
      Expr _ (IncDec Pre io _) | (op, io) `elem` [(Neg, Dec), (Plus, Inc)] -> " "
      _ -> mempty

typeNameDoc :: TypeName -> Doc ann
typeNameDoc (TypeName ws ty) = case declarator ty "" of
  "" -> hsep (map pretty ws)
  d@('[' : _) -> hsep (map pretty ws) <> pretty d
  d -> hsep (map pretty ws) <+> pretty d

-- | The declarator for a type around a name (empty: abstract declarator).
-- Pointers bind looser than arrays, so a pointer inside an array needs
-- parentheses: @int (*p)[3]@ versus @int *p[3]@.
declarator :: CType -> String -> String
declarator ty inner = case ty of
  TInt _ -> inner
  TPtr t -> declarator t ('*' : inner)
  TFunPtr ret ps -> declarator ret ("(*" ++ wrap inner ++ ")(" ++ paramList ps ++ ")")
  TArray t n -> declarator t (wrap inner ++ "[" ++ show n ++ "]")
  TStruct _ -> inner
  TUnion _ -> inner
  TBitField e _ -> declarator e inner
  where
    wrap s@('*' : _) = "(" ++ s ++ ")"
    wrap s = s
    paramList [] = "void"
    paramList ps = intercalate ", " (map paramTy ps)
    paramTy = \case
      TInt k -> intercalate " " (canonicalSpelling k)
      TPtr e -> paramTy e ++ " *"
      TFunPtr r ps2 -> paramTy r ++ " (* )(" ++ paramList ps2 ++ ")"
      TArray e _ -> paramTy e ++ "[]"
      TBitField e _ -> paramTy e
      sty@(TStruct _) -> spellStructType sty
      sty@(TUnion _) -> spellStructType sty
