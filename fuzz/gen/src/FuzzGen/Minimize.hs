-- | Greedy test-case reduction. Given a predicate that recompiles and reruns
-- a program and says whether it still shows the failure, shrink first the
-- list of printed expressions, then unused locals, then the expression
-- tree (a node becomes one of its operands, cast back to the node's type,
-- or a constant of its value). Every candidate must still type-check and
-- evaluate without UB under the interpreter, so a reduced case is as
-- trustworthy as the original.
module FuzzGen.Minimize
  ( minimizeProgram
  )
where

import Data.Either (fromRight)
import Data.IORef
import Data.List (nub)
import FuzzGen.Build
import FuzzGen.CType
import FuzzGen.Expr
import FuzzGen.Interp
import FuzzGen.Program

-- | @minimizeProgram t budget stillFails line prog@: @line@ is the first
-- printed line that went wrong, if known. @budget@ bounds the number of
-- predicate calls (each is a compile and a run).
minimizeProgram :: Target -> Int -> (Program -> IO Bool) -> Maybe Int -> Program -> IO Program
minimizeProgram t budget stillFails line prog0 = do
  calls <- newIORef (0 :: Int)
  let check p
        | not (valid p) = pure False
        | otherwise = do
            n <- readIORef calls
            if n >= budget
              then pure False
              else modifyIORef' calls (+ 1) >> stillFails p
  -- 1. one expression, if the failing line is known
  p1 <- case line of
    Just j | j < length (progExprs prog0) -> do
      let single = prog0 {progExprs = [progExprs prog0 !! j]}
      ok <- check single
      pure (if ok then single else prog0)
    _ -> pure prog0
  -- 2. drop expressions one at a time
  p2 <- dropExprs check p1
  -- 3. drop unused locals, 4. shrink the expression trees, then drop the
  -- locals the shrinking made unused
  p3 <- pruneVars check p2
  p4 <- shrinkTrees t check p3
  pruneVars check p4
  where
    valid p = case (checkProgram t p, expectedLines t p) of
      (Right (), Right _) -> True
      _ -> False

pruneVars :: (Program -> IO Bool) -> Program -> IO Program
pruneVars check p = do
  let used = nub (concatMap varsOf (progExprs p))
      pruned = p {progVars = [v | v <- progVars p, vdName v `elem` used]}
  if length (progVars pruned) == length (progVars p)
    then pure p
    else do
      ok <- check pruned
      pure (if ok then pruned else p)

dropExprs :: (Program -> IO Bool) -> Program -> IO Program
dropExprs check = go 0
  where
    go i p
      | length (progExprs p) <= 1 || i >= length (progExprs p) = pure p
      | otherwise = do
          let es = progExprs p
              cand = p {progExprs = take i es ++ drop (i + 1) es}
          ok <- check cand
          if ok then go i cand else go (i + 1) p

shrinkTrees :: Target -> (Program -> IO Bool) -> Program -> IO Program
shrinkTrees t check = loop
  where
    loop p = do
      r <- firstM check (candidates p)
      maybe (pure p) loop r
    candidates p =
      [ p {progExprs = take i es ++ [e'] ++ drop (i + 1) es}
      | let es = progExprs p
      , (i, e) <- zip [0 ..] es
      , e' <- shrinkExpr t p e
      ]

-- | Smaller replacements for one node of an expression, largest cuts first.
shrinkExpr :: Target -> Program -> Expr -> [Expr]
shrinkExpr t p e =
  [ modifyAt path (const r) e
  | (path, n) <- universe e
  , r <- replacements n
  , exprSize r < exprSize n
  ]
  where
    tenv = typeEnvOf (progVars p)
    venv = fromRight mempty (valueEnvOf t (progVars p))
    replacements n = case decay (exprType n) of
      TInt k ->
        [adapt k d | (_ : _, d) <- universe n, isInt d]
          ++ [constExpr t k v | Right v <- [eval t tenv venv n]]
          ++ [constExpr t k 0]
      _ -> []
    isInt c = case decay (exprType c) of
      TInt _ -> True
      _ -> False
    adapt k c = if valueKind c == k then c else castExpr k c

firstM :: (a -> IO Bool) -> [a] -> IO (Maybe a)
firstM _ [] = pure Nothing
firstM f (x : xs) = do
  ok <- f x
  if ok then pure (Just x) else firstM f xs
