-- | The type checker: derives every node's C type bottom-up from the
-- variables' declared types, constant spellings and type names alone,
-- ignoring the generator's annotations, then compares. It runs as an
-- assertion on every generated program.
module FuzzGen.TypeCheck
  ( TypeEnv
  , FuncEnv
  , TypeError (..)
  , inferType
  , inferTypeWith
  , checkAnnotations
  , checkAnnotationsWith
  , checkTypeName
  , baseKindOf
  )
where

import Control.Monad (unless, when, zipWithM_)
import Data.Map.Strict (Map)
import Data.Map.Strict qualified as Map
import FuzzGen.CType
import FuzzGen.Expr
import FuzzGen.Literal

type TypeEnv = Map String CType

type FuncEnv = Map String FuncSig

data TypeError = TypeError {tePath :: Path, teMessage :: String}
  deriving (Eq, Show)

-- | The type of an expression as written (before array-to-pointer
-- conversion), computed without reading any 'exprType'.
inferType :: Target -> TypeEnv -> Expr -> Either TypeError CType
inferType t = inferTypeWith t Map.empty

inferTypeWith :: Target -> FuncEnv -> TypeEnv -> Expr -> Either TypeError CType
inferTypeWith t fenv env = infer t fenv env []

infer :: Target -> FuncEnv -> TypeEnv -> Path -> Expr -> Either TypeError CType
infer t fenv env path (Expr _ node) = case node of
  Var x -> maybe (bad ("unbound variable " ++ x)) Right (Map.lookup x env)
  Lit s -> case literalTypeOf t s of
    Just (_, k) -> Right (TInt k)
    Nothing -> bad ("not an integer constant with a standard type: " ++ s)
  Unary op a -> do
    ta <- operand 0 a
    case (op, ta) of
      (LogNot, _) | isScalar ta -> Right (TInt KInt)
      (_, TInt k) -> Right (TInt (promote t k))
      _ -> bad ("unary " ++ unOpSymbol op ++ " on " ++ show ta)
  Binary op a b -> do
    ta <- operand 0 a
    tb <- operand 1 b
    binaryType op ta tb
  Cond c a b -> do
    tc <- operand 0 c
    unless (isScalar tc) (bad "?: condition is not scalar")
    ta <- operand 1 a
    tb <- operand 2 b
    case (ta, tb) of
      (TInt ka, TInt kb) -> Right (TInt (usualArith t ka kb))
      (TPtr _, TPtr _) | ta == tb -> Right ta
      _ -> bad ("?: arms " ++ show ta ++ " and " ++ show tb)
  Cast tn a -> do
    ta <- operand 0 a
    either bad pure (checkTypeName tn)
    case (tnType tn, ta) of
      (TInt _, TInt _) -> Right (tnType tn)
      _ -> bad ("cast from " ++ show ta ++ " to " ++ show (tnType tn))
  Comma a b -> operand 0 a >> operand 1 b
  SizeofType tn -> either bad (const (Right sizeT)) (checkTypeName tn)
  SizeofExpr a -> infer t fenv env (path ++ [0]) a >> Right sizeT
  Call f args -> case Map.lookup f fenv of
    Nothing -> bad ("unbound function " ++ f)
    Just (FuncSig ret ps) -> do
      when (length args /= length ps) $
        bad ("call to " ++ f ++ ": expected " ++ show (length ps) ++ " args, got " ++ show (length args))
      zipWithM_ checkArg [0 ..] (zip args ps)
      Right ret
      where
        checkArg i (a, pty) = do
          ta <- operand i a
          case (ta, pty) of
            (TInt _, TInt _) -> Right ()
            _ -> bad ("call to " ++ f ++ " arg " ++ show i ++ ": cannot pass " ++ show ta ++ " to " ++ show pty)
  where
    bad msg = Left (TypeError path msg)
    operand i e = decay <$> infer t fenv env (path ++ [i]) e
    sizeT = TInt KULong
    isScalar = \case
      TInt _ -> True
      TPtr _ -> True
      TArray _ _ -> False
    binaryType op ta tb = case (ta, tb) of
      (TInt ka, TInt kb)
        | isShiftOp op -> Right (TInt (promote t ka))
        | isComparisonOp op || isLogicalOp op -> Right (TInt KInt)
        | otherwise -> Right (TInt (usualArith t ka kb))
      (TPtr _, TInt _) | op `elem` [Add, Sub] -> Right ta
      (TInt _, TPtr _) | op == Add -> Right tb
      (TPtr _, TPtr _)
        | ta == tb && op == Sub -> Right (TInt KLong) -- ptrdiff_t
        | ta == tb && isComparisonOp op -> Right (TInt KInt)
      _ | isLogicalOp op && isScalar ta && isScalar tb -> Right (TInt KInt)
      _ -> bad ("binary " ++ binOpSymbol op ++ " on " ++ show ta ++ " and " ++ show tb)

-- | A type name must spell its base kind and be a complete object type.
checkTypeName :: TypeName -> Either String ()
checkTypeName (TypeName ws ty) = do
  case specifiersKind ws of
    Just k | k == baseKindOf ty -> Right ()
    _ -> Left ("specifiers " ++ unwords ws ++ " do not name the base of " ++ show ty)
  complete ty
  where
    complete = \case
      TArray e n -> when (n < 1) (Left "array of nonpositive size") >> complete e
      _ -> Right ()

baseKindOf :: CType -> IntKind
baseKindOf = \case
  TInt k -> k
  TPtr ty -> baseKindOf ty
  TArray ty _ -> baseKindOf ty

-- | Check every node's annotation against the inferred type.
checkAnnotations :: Target -> TypeEnv -> Expr -> Either TypeError ()
checkAnnotations t = checkAnnotationsWith t Map.empty

checkAnnotationsWith :: Target -> FuncEnv -> TypeEnv -> Expr -> Either TypeError ()
checkAnnotationsWith t fenv env = go []
  where
    go path e = do
      ty <- infer t fenv env path e
      unless (ty == exprType e) $
        Left (TypeError path ("annotated " ++ show (exprType e) ++ " but is " ++ show ty))
      zipWithM_ (\i c -> go (path ++ [i]) c) [0 ..] (children e)
